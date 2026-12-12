# visp 工作计划：上下文压缩（Context Compaction）

## 概述

依据 `docs/design/2026-12-12-context-compaction-design.md`（下称「设计稿」），实现基于 checkpoint 的历史折叠压缩：

- **不变量**：DB 与内存 history 保留全量原始消息；TUI 回放不变。压缩只影响「发送给 LLM 的视图」。
- **触发**：① 回合起点自动压缩（预算超 `trigger_ratio`）；② `/compact` 手动压缩（空闲会话）。
- **产物**：`session_checkpoint` 表一行 = 一段前缀的摘要 + 边界指纹 + 审计字段；恢复与组装时按折叠视图发送。
- **分层**：`visp-context` 纯逻辑（切割点/摘要输入/视图折叠）；`visp-core` 契约与装配（`CheckpointStore`、账本锚点、prompt 折叠）；`visp-db` 持久化；`visp-config` 配置与模板；`visp-daemon` 执行器与触发；`visp-command`/`visp-tui` 手动命令。

范围外（设计稿 §9）：改写/删除原始消息、RAG 召回、前端回滚/分叉、回合内（mid-loop）压缩执行、跨会话语义摘要、摘要质量自动评估。

**落地约定（实施前需确认的细节收敛）**

| 项 | 决定 |
|---|---|
| 哈希 | 复用 workspace `sha2`（`visp-core`/`visp-context` 新增依赖 `sha2.workspace = true`），不引入 md5 |
| 边界指纹 | 对 `cut-1` 与 `cut` 两条消息计算 `hex(sha256("{role}\x1f{message_id}\x1f{sha256(content)}"))[..16]`，仅依赖这两条消息 |
| UPSERT 唯一键 | `(session_id, up_to_index)`，冲突时覆盖 summary/审计字段并重指向 `prev_checkpoint_id` |
| 折叠伪消息 | 以 `role=User` 注入，内容前缀固定「以下是此前对话的结构化摘要」，计入预算、不落库、不参与 message_id 序列 |
| 摘要请求形态 | 复用 `LlmProvider::chat_stream` 并**收集到结束**（provider 无独立非流式接口），`tools` 传空切片，`temperature=0`，`stream` 由 provider 决定 |
| `system_tokens_override` | 由 daemon 从 `prompt_snapshot` 按 `provider/model` 查真值注入 `AgentLoopContext`，替代 `Message::system().estimated_tokens` |
| 自动压缩的可见性 | 无前端提示，仅 `tracing` 日志；`/compact` 有终态帧 + 一行 transient 状态文本 |

---

## 步骤 1：visp-core 基础契约（类型 / trait / 边界指纹）

### 1a：`CompactionCheckpoint` 与边界指纹

新增 `crates/visp-core/src/compaction.rs`：

- `CompactionCheckpoint { session_id, up_to_index, summary, prev_checkpoint_id, boundary_fingerprint, input_tokens, output_tokens, provider, model, template_version, summary_tokens, created_at, updated_at }`。
- `summary_tokens()`：摘要文本的 token 估算（复用 `message.rs` 的 `estimate_tokens`）。
- `boundary_fingerprint(history: &[Message], cut: usize) -> Option<String>`：取 `cut-1` 与 `cut` 两条消息；`cut == 0`、`cut >= len`、任一消息无 `message_id` 时返回 `None`。
- `summary_pseudo_message(summary: &str) -> Message`：构造折叠伪消息（`role=User`、固定前缀、无 message_id、`estimated_tokens` 由内容估算）。

#### 🔴 红 — 测试（`crates/visp-core/src/compaction_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `fingerprint_is_stable` | 同一 history 连续两次计算结果相同 |
| 2 | `fingerprint_changes_on_content` | 修改 `cut-1` 消息内容 → 指纹变化 |
| 3 | `fingerprint_changes_on_role` | 修改角色 → 指纹变化 |
| 4 | `fingerprint_changes_on_message_id` | 修改 message_id → 指纹变化 |
| 5 | `fingerprint_ignores_far_messages` | 修改 `cut-3` 消息 → 指纹不变 |
| 6 | `fingerprint_rejects_edges` | `cut=0`、`cut=len`、无 message_id → `None` |
| 7 | `pseudo_message_shape` | 角色为 User、含固定前缀、无 message_id、token 估算 > 0 |
| 8 | `summary_tokens_nonzero` | 非空摘要 `summary_tokens() > 0`，空摘要为 0 |

#### 🟢 绿 — 实现

`compaction.rs` + `Cargo.toml` 增加 `sha2.workspace = true`；`lib.rs` 导出。

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core compaction
cargo clippy -p visp-core -- -D warnings
cargo fmt -- --check
```

#### 📦 提交

```
feat(core): add compaction checkpoint types and boundary fingerprint
```

### 1b：`CheckpointStore` trait

在 `crates/visp-core/src/session.rs`（或 `compaction.rs`）定义：

```rust
pub trait CheckpointStore: Send + Sync {
    fn latest_checkpoint(&self, session_id: &str) -> Result<Option<CompactionCheckpoint>, SessionError>;
    fn insert_checkpoint(&self, cp: &CompactionCheckpoint) -> Result<(), SessionError>;
    fn list_checkpoints(&self, session_id: &str) -> Result<Vec<CompactionCheckpoint>, SessionError>;
}
```

#### 🔴 红 — 测试

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `store_is_object_safe` | `let _: &dyn CheckpointStore = &FakeStore;` 可编译 |
| 2 | `fake_store_roundtrip` | 真相/假实现插入后能按 latest 读回（验证语义约定） |

#### 🟢 绿 — 实现

trait + 轻量 `FakeCheckpointStore`（仅 `#[cfg(test)]`），供后续 crate 测试复用（必要时提到 `pub` 测试工具）。

#### 📦 提交

```
feat(core): add CheckpointStore trait
```

---

## 步骤 2：visp-context 纯逻辑（切割点 / 摘要输入 / 折叠视图）

新增 `crates/visp-context/src/compaction/{cut.rs,summary_input.rs,fold.rs}`（`mod compaction;` 单一入口），零 IO、零 LLM 依赖。

### 2a：切割点选择 `select_cut_point`

```rust
pub struct CutPolicy { pub keep_recent_turns: usize, pub target_tokens: u64, pub current_tokens: u64 }
pub fn select_cut_point(history: &[Message], prev_up_to: usize, policy: &CutPolicy) -> Option<usize>;
```

规则（设计稿 §5）：cut 必须 > `prev_up_to`；落在回合边界（assistant 之后、下一个 user 之前）；不切开 assistant(tool_calls)/tool 配对；cut 之后至少保留 `keep_recent_turns` 个完整回合且余量满足 `target_ratio`，不足则向前扩大范围；`skip_context` 消息不计入「保留回合」，但允许留在被压缩段。

#### 🔴 红 — 测试（`cut_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `empty_history_none` | 空历史 → `None` |
| 2 | `short_history_none` | 不足 `keep_recent_turns` 个回合 → `None` |
| 3 | `cut_on_turn_boundary` | 正常历史：cut 前一条为 assistant、后一条为 user |
| 4 | `never_splits_tool_pair` | 属性测试：随机 500 条合法历史 × 随机预算，断言 cut 处不出现 `tool` 在 cut 后而 `tool_calls` 在 cut 前 |
| 5 | `respects_prev_up_to` | 已有 checkpoint 时 cut > `prev_up_to` |
| 6 | `expands_when_insufficient` | 余量不足时向前扩大压缩范围（cut 更小） |
| 7 | `no_progress_when_all_folded` | 全被前序 checkpoint 覆盖 → `None` |
| 8 | `skips_skip_context_in_turn_count` | `skip_context` 消息不参与保留回合计数 |
| 9 | `preserves_first_user_anchor` | 首条 user 消息不进入摘要输入（由 2b 保证，此处断言 cut 不覆盖首个回合除非必要） |

#### 🟢 绿 — 实现

`cut.rs`，工具配对扫描用「assistant 含 tool_calls → 紧随其后 tool 消息」的状态机。

#### 🧪 测试

```bash
cargo test -p visp-context cut_
cargo clippy -p visp-context -- -D warnings
```

#### 📦 提交

```
feat(context): add compaction cut-point selection
```

### 2b：摘要输入构建 `build_summary_input`

```rust
pub struct SummaryInput { pub prev_summary: Option<String>, pub messages_text: String, pub dropped_count: usize, pub estimated_tokens: u64 }
pub fn build_summary_input(history: &[Message], prev_summary: Option<&str>, cut: usize, limit_tokens: u64) -> SummaryInput;
```

规则：跳过 `skip_context`；工具输出 ≤ 2000 字符、助手文本 ≤ 4000 字符（截断加 `[truncated]`）；首条 user 请求固定保留；总量超 `limit_tokens` 时从最旧消息开始丢弃并插入 `[N 条消息因体量省略]`。

#### 🔴 红 — 测试（`summary_input_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `includes_prev_summary_head` | 前序摘要置于最前，并带「增量更新」提示 |
| 2 | `truncates_tool_output` | 3000 字符工具输出 → ≤2000 + `[truncated]` |
| 3 | `truncates_assistant_text` | 6000 字符助手文本 → ≤4000 + `[truncated]` |
| 4 | `drops_oldest_when_over_limit` | 超总量时丢弃最旧，插入省略标注，保留首条 user 与最新消息 |
| 5 | `excludes_skip_context` | `skip_context` 消息不出现 |
| 6 | `excludes_folded_prefix` | 仅取 `[prev_up_to, cut)` 区间 |
| 7 | `empty_range_yields_empty` | `cut <= prev_up_to` → 空输入、`estimated_tokens=0` |
| 8 | `limit_is_respected` | 结果 token 估算 ≤ `limit_tokens`（允许单条最小保留带来的 1 条超限，官方约束：至少保留首条 user） |

#### 🟢 绿 — 实现

纯字符串拼接，序列化格式固定为 `[seq] role: content`，便于模板占位符 `{messages}` 直接替换。

#### 📦 提交

```
feat(context): build compaction summary input
```

### 2c：折叠视图 `fold_history`

```rust
pub fn fold_history(history: &[Message], checkpoint: Option<&CompactionCheckpoint>) -> FoldView;
pub struct FoldView { pub messages: Vec<Message>, pub folded_from: Option<usize>, pub pseudo: Option<Message> }
```

#### 🔴 红 — 测试（`fold_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `no_checkpoint_passthrough` | 无 checkpoint → 全量 history（引用相等/长度相等） |
| 2 | `checkpoint_prefixes_pseudo` | 有 checkpoint → `[伪消息] + history[up_to_index..]` |
| 3 | `up_to_index_out_of_range_falls_back` | 越界 → 回退全量，`folded_from=None` |
| 4 | `skip_context_filtered_after_fold` | 折叠后仍过滤 `skip_context` |
| 5 | `fold_reduces_tokens` | 摘要远小于被覆盖段时总量下降 |
| 6 | `pseudo_not_persisted_marker` | 伪消息无 message_id（保证不进 DB/不参与 seq 分配） |

#### 🧪 测试

```bash
cargo test -p visp-context
cargo clippy -p visp-context -- -D warnings
```

#### 📦 提交

```
feat(context): add checkpoint-aware history fold view
```

### 2d：摘要模板渲染 `render_summary_prompt`

```rust
pub fn render_summary_prompt(template: &SummaryTemplate, input: &SummaryInput, language: &str, target_tokens: u64) -> Result<SummaryPrompt, CompactionError>;
pub struct SummaryPrompt { pub system: String, pub user: String }
```

占位符：`{prev_summary}` `{messages}` `{target_tokens}` `{language}`；缺失必需占位符返回 `Err`（由调用方决定回退内置）。

#### 🔴 红 — 测试（`summary_template_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `renders_all_placeholders` | 四个占位符全部替换，无残留 `{...}` |
| 2 | `empty_prev_summary` | 无前序摘要 → 替换为空串且提示语不残留 |
| 3 | `missing_placeholder_errors` | 模板缺 `{messages}` → `Err` |
| 4 | `unicode_content_preserved` | 中文/emoji 内容原样输出（不按字节切片） |

#### 📦 提交

```
feat(context): render compaction summary prompt template
```

---

## 步骤 3：visp-db 持久化（schema v8 + repo）

### 3a：迁移与 `CheckpointRepo`

- `schema.rs`：`VERSION = 8`，新增 `session_checkpoint` 建表语句（设计稿 §3.1 字段）与 `CREATE INDEX IF NOT EXISTS idx_checkpoint_session ON session_checkpoint(session_id, id)`；
- `checkpoint_repo.rs`：`insert`（`ON CONFLICT(session_id, up_to_index) DO UPDATE`）、`latest`（`ORDER BY up_to_index DESC, id DESC LIMIT 1`）、`list`；
- `SqliteSessionStore` 实现 `CheckpointStore`；`delete` 会话时清理 checkpoint。

#### 🔴 红 — 测试（`checkpoint_repo_tests.rs`、扩展 `schema_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `migrate_v7_to_v8` | 旧库跑迁移后 `user_version=8` 且表存在 |
| 2 | `migrate_idempotent` | 连续两次 `Migrator::run` 无报错 |
| 3 | `insert_then_latest` | 插入后 `latest` 返回同一行（字段逐项断言） |
| 4 | `upsert_same_boundary` | 同 `(session_id, up_to_index)` 再插 → 仅 1 行，summary/prev 更新 |
| 5 | `two_boundaries_latest_wins` | 两个不同 `up_to_index` → `latest` 返回较大者 |
| 6 | `list_ordered` | `list` 按 `up_to_index ASC` |
| 7 | `session_delete_cascades` | 删除会话后 checkpoint 不存在 |
| 8 | `cross_session_isolation` | 不同 session 的 checkpoint 互不可见 |

#### 🟢 绿 — 实现

纯新增迁移，不改既有表。

#### 🧪 测试

```bash
cargo test -p visp-db
cargo clippy -p visp-db -- -D warnings
```

#### 📦 提交

```
feat(db): add session_checkpoint table and repository (schema v8)
```

---

## 步骤 4：visp-config 配置节与模板加载

### 4a：`[compaction]` 配置节

```rust
pub struct CompactionSection {
    pub enabled: bool,               // false
    pub trigger_ratio: f32,          // 0.75
    pub target_ratio: f32,           // 0.30
    pub keep_recent_turns: usize,    // 3
    pub max_summary_tokens: u32,     // 2000
    pub timeout_secs: u64,           // 60
    pub failure_cooldown_turns: u32, // 3
    pub summary_provider: Option<String>, // 跟随
    pub summary_model: Option<String>,    // 跟随
    pub summary_max_context_tokens: u64,  // 0 = 跟随会话模型窗口
    pub summary_template_path: Option<String>, // 相对项目根
}
```

- `DaemonConfig.compaction`、`Default`、项目级 `compaction_overrides` + `merge_compaction_section`；
- 校验：`target_ratio < trigger_ratio ≤ 1.0`；`summary_model` 显式指定且 `summary_max_context_tokens == 0` → 维持跟随 + warning（设计稿 §7）。

#### 🔴 红 — 测试（`config_tests.rs` 追加）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `compaction_default_enabled_false` | 默认关闭、阈值/目标比为 0.75/0.3 |
| 2 | `parse_partial_section` | 仅写 `enabled=true` 其余取默认 |
| 3 | `merge_project_overrides` | 项目级仅覆盖 `keep_recent_turns`，全局其余保留 |
| 4 | `invalid_ratios_rejected` | `target_ratio >= trigger_ratio` → 校验错误 |
| 5 | `summary_model_zero_window_follows` | 显式 model + 窗口 0 → 视为跟随并产生 warning |
| 6 | `unknown_field_ignored_or_errored` | 按现有 serde 策略与其它节一致（回归一致性） |

### 4b：摘要模板加载 `SummaryTemplate`

- `DEFAULT_SUMMARY_TEMPLATE`（常量，含版本 `v1`：system 段固定角色与硬约束 + user 段四占位符）；
- `SummaryTemplate::load(path: Option<&Path>) -> (Self, Vec<Warning>)`：文件缺失/不可读 → 内置 + warning；占位符缺失 → 内置 + warning；
- `version_tag()`：内置版本号，或覆盖文件内容 hash 前 8 位。

#### 🔴 红 — 测试（`summary_template_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `builtin_has_all_placeholders` | 内置模板四占位符齐全、`version_tag=="v1"` |
| 2 | `loads_override_file` | 临时文件内容生效，`version_tag` 为 8 位十六进制 |
| 3 | `missing_file_falls_back` | 不存在的路径 → 内置 + warning |
| 4 | `broken_placeholder_falls_back` | 缺 `{messages}` → 内置 + warning |
| 5 | `no_path_uses_builtin` | `None` → 内置且无 warning |

#### 🧪 测试

```bash
cargo test -p visp-config compaction
cargo test -p visp-config summary_template
```

#### 📦 提交

```
feat(config): add [compaction] section and summary template loading
```

---

## 步骤 5：visp-core 装配（折叠视图 + 账本 + 恢复）

### 5a：`AgentLoopContext` 扩展

- 新增 `checkpoint: Option<CompactionCheckpoint>`、`system_tokens_override: Option<u64>`、`compaction: CompactionPolicy`（由 daemon 传入的已解析阈值）；
- 新增 `reset_usage_anchor()`：清空 `anchor_prompt_tokens`、`status` 锚点与 `pending_append_tokens`（`agent.rs:484` 附近状态）。

### 5b：`setup_iteration` 走折叠视图

- `agent_loop.rs:240`：取 `fold_history(&ctx.history, ctx.checkpoint.as_ref())`，把 `messages` 传入 `PromptBuilder::build_with_ledger`（`prompt.rs:85`）；
- `prompt.rs` 支持 `system_tokens_override`：`Some(v)` 时以 `v` 作为 `system_tokens` 传给 `TrimContext`，否则沿用 `Message::system().estimated_tokens`；
- 保持 `render_tool_guide`（`agent.rs:830`）与 `cleanup_orphan_tool_uses`（`agent.rs:762`）顺序不变；
- 剪裁索引基于折叠后的 history 重建（`ContextTrimmer` 入参即折叠视图）。

### 5c：恢复路径注入 checkpoint

- `session.rs`（`start_loop`，约 `:350`）与 `GetSession`/`JoinSession`：加载 `latest_checkpoint` → `boundary_fingerprint(history, up_to_index)` 校验 → 通过则注入 `ctx.checkpoint`，失败则全量 + 告警并清空锚点。

#### 🔴 红 — 测试（`agent_loop_tests.rs`、`session_tests.rs` 追加）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `prompt_uses_folded_history` | 有 checkpoint 时首次请求 messages = 伪消息 + 尾部；捕获 provider 入参断言 |
| 2 | `no_checkpoint_regression` | 无 checkpoint 时行为与现状逐条一致（复用现有 snapshots/断言） |
| 3 | `system_tokens_override_applied` | `Some(5000)` 时 `TrimContext.system_tokens == 5000` |
| 4 | `system_tokens_override_none_uses_estimate` | 未注入时等于 `Message::system().estimated_tokens` |
| 5 | `reset_usage_anchor_clears` | 重置后 `anchor_prompt_tokens=None`、pending 归零 |
| 6 | `resume_with_valid_checkpoint` | 恢复会话首轮即折叠视图 |
| 7 | `resume_fingerprint_mismatch_falls_back` | 篡改边界消息 → 全量 + warning |
| 8 | `resume_up_to_index_out_of_range` | 越界 → 全量 + warning |
| 9 | `skip_context_plus_checkpoint` | 两者叠加时过滤结果正确 |
| 10 | `trimmer_sees_folded_len` | `ContextTrimmer` 收到的 history 长度为折叠后长度 |

#### 🟢 绿 — 实现

改动集中在 `agent.rs`（ctx 字段/重置）、`agent_loop.rs`（fold 与 override）、`prompt.rs`（override）、`session.rs`（恢复校验）。

#### 🧪 测试

```bash
cargo test -p visp-core
cargo clippy -p visp-core -- -D warnings
```

#### 📦 提交

```
feat(core): assemble prompts from checkpoint fold view
```

---

## 步骤 6：visp-daemon 执行器与触发

### 6a：摘要执行器 `Compactor`

新增 `crates/visp-daemon/src/compactor.rs`：

- `run(session, cut, policy, provider, cancel) -> Result<CompactionCheckpoint, CompactionError>`；
- 流程：`build_summary_input`（limit = `summary_max_context_tokens × 0.6`，跟随会话模型时取 `LlmConfig.max_context_tokens`）→ `render_summary_prompt` → `chat_stream`（空 tools、`temperature=0`）**收集到结束** → 校验非空与 ≤ `max_summary_tokens`（不合格重试一次）→ 写 checkpoint（`insert_checkpoint`）→ 返回；
- 失败：超时（`timeout_secs`）/ 取消（复用会话 `CancellationToken`）/ 写库失败 → 不写 checkpoint，`failure_cooldown_turns` 计数。

#### 🔴 红 — 测试（`compactor_tests.rs`，用 `MockProvider`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `success_writes_checkpoint` | 正常摘要 → 落库，字段（provider/model/tokens/指纹/版本）齐全 |
| 2 | `no_tools_sent` | Mock 断言收到 `tools.is_empty()` 且 `temperature==0` |
| 3 | `timeout_aborts` | 将超时设 1ms / Mock 挂起 → 无 checkpoint、错误类型为超时 |
| 4 | `cancel_aborts` | 触发 `CancellationToken` → 无 checkpoint |
| 5 | `empty_summary_retries_once` | 首次空、二次有效 → 成功且只调用 2 次 |
| 6 | `too_long_summary_retries_once_then_abort` | 两次超长 → 失败、无 checkpoint |
| 7 | `db_failure_keeps_memory_view` | `insert_checkpoint` 报错 → 返回失败、视图不变 |
| 8 | `cooldown_suppresses_retry` | 连续失败后 `failure_cooldown_turns` 内不再自动尝试 |
| 9 | `follows_session_model_by_default` | 未配置 summary_model → checkpoint 记录会话模型 |
| 10 | `explicit_summary_model_overrides` | 配置 `summary_model` → checkpoint 记录该值 |

### 6b：回合起点触发与互斥

- `orchestrator` 回合起点（`start_loop`/首 iteration 之前）：用 `compute_deficit`（`visp-context/src/engine.rs:63`）判定；超 `trigger_ratio` → 取 `compacting` 会话级互斥 → 执行 `Compactor` → 成功后重置账本锚点、重新装载 checkpoint；
- `system_tokens_override`：从 `prompt_snapshot`（`visp-daemon/src/prompt_snapshot.rs`）按 `provider/model` 读真值注入 `AgentLoopContext`；
- 失败/cooldown 只记日志，不阻断回合。

#### 🔴 红 — 测试（`compaction_trigger_tests.rs`）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `below_trigger_skips` | 预算充足 → 不调用 provider、无 checkpoint |
| 2 | `over_trigger_compacts_before_first_call` | 超阈值 → 首个 LLM 请求即折叠视图 |
| 3 | `compacting_mutex_blocks_reentry` | 压缩中再次触发 → 直接跳过/拒绝，无第二次摘要调用 |
| 4 | `flag_cleared_on_failure` | 失败后互斥标志释放，下一回合可重试（超出 cooldown 后） |
| 5 | `logging_fields_present` | 日志含 `session_id/occupied/available/ratio/over_trigger`（用 tracing 测试订阅断言） |
| 6 | `system_tokens_override_from_snapshot` | 快照表有该 provider/model → 注入值等于快照 `estimated_tokens` |
| 7 | `chained_compaction_includes_prev` | 连续两次压缩：第二次摘要输入首部含第一次摘要 |

### 6c：`/compact` 手动命令

- `service.rs`：在受理守卫（`decide_user_input` / `has_inflight_loop`）之后处理 `Compact`，忙碌 → `SessionBusy`；空闲 → 置 `compacting` → 同一执行例程（跳过 trigger 判定）→ 返回终态帧 + transient 状态文本（`已压缩 N 条消息` / `无需压缩` / 错误帧）。

#### 🔴 红 — 测试（`service_tests.rs` 追加）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `compact_idle_success_status_line` | 成功 → 终态帧 + 「已压缩 N 条消息」，消息条数与 checkpoint 一致 |
| 2 | `compact_nothing_to_do` | 无可用切割点 → 终态帧 + 「无需压缩」 |
| 3 | `compact_busy_rejected` | 回合进行中 → `SessionBusy`，无 checkpoint |
| 4 | `compact_double_rejected` | 压缩执行期内第二次 → `SessionBusy` |
| 5 | `compact_failure_error_frame` | provider 失败 → 错误帧，generating 可复位 |
| 6 | `compact_transient_line_not_persisted` | 状态文本不落 DB、不进 history |

#### 🧪 测试

```bash
cargo test -p visp-daemon
cargo clippy -p visp-daemon -- -D warnings
```

#### 📦 提交

```
feat(daemon): add compaction executor, auto trigger and /compact handling
```

---

## 步骤 7：手动命令入口（visp-command + visp-tui）

### 7a：`visp-command` 新增 `Compact`

- `Command::Compact` + 解析 `"/compact"`；`/compact` 带多余参数 → 视为未知命令（与现有未知命令一致）。

#### 🔴 红 — 测试

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `parse_compact` | `"/compact"` → `Compact` |
| 2 | `parse_compact_extra_args` | `"/compact now"` → 未知/不支持（按现有策略） |
| 3 | `help_lists_compact` | 帮助文本包含 `/compact` |

### 7b：TUI pending 标志与状态行

- 参照 `/init*` 的 pending 模式：发送 user input 到 daemon，不本地执行；
- `StatusUpdate`（`visp-tui/src/event.rs:1374`）中的 transient 文本渲染为一行状态，不写入 message 列表；
- `Done` 处理（`event.rs:1415`）确保 `generating` 复位（成功/失败/无需压缩三条路径）。

#### 🔴 红 — 测试（`event_tests.rs` 追加）

| # | 测试用例 | 描述 |
|---|---|---|
| 1 | `compact_sets_pending` | 提交 `/compact` 后 pending 标志置位 |
| 2 | `status_update_renders_transient` | 状态行可见但不进入 history |
| 3 | `done_after_compact_resets_generating` | `Done` 后 `generating=false` |
| 4 | `error_after_compact_resets_generating` | 错误帧后同样复位（不卡死） |

#### 🧪 测试

```bash
cargo test -p visp-command
cargo test -p visp-tui
```

#### 📦 提交

```
feat(command,tui): add /compact command and transient status line
```

---

## 步骤 8：验收与回归

| # | 验收项（对应设计稿 §10） | 落地方式 |
|---|---|---|
| 1 | 200 条消息触发自动压缩，发送内容 = 摘要 + 尾部 | `visp-daemon/tests/compaction_e2e.rs`，`MockProvider` 捕获请求 |
| 2 | 压缩后 occupied 显著低于 target 线 | 同上，断言下一次请求 `estimated_tokens` 下降比例 |
| 3 | 重启 resume 仍为折叠视图，TUI 回放全量 | 集成测试：重开 `SqliteSessionStore` + 恢复 agent |
| 4 | `/compact` 成功/忙碌/无内容/失败四条路径与门禁复位 | 步骤 6c/7b 测试汇总 |
| 5 | 切割点永不拆 tool 配对 | 步骤 2a 属性测试（500 随机历史） |
| 6 | 摘要失败/超时/超长不阻断会话 | 步骤 6a 测试 |
| 7 | 切模型（窗口变化）后 checkpoint 保留并重算预算 | 集成测试：改 `max_context_tokens` 后下回合再压缩 |
| 8 | 连续压缩成链，摘要包含前序 | 步骤 6b-7 |
| 9 | 全部逻辑可离线单测 | 无真实 LLM 依赖（Mock） |
| 10 | 边界篡改触发回退 + 同边界 UPSERT 覆盖 | 步骤 1a/5c + 3a-4 |

最终门禁：

```bash
cargo build --workspace
cargo clippy --workspace -- -D warnings
cargo fmt -- --check
cargo test --workspace
```

#### 📦 提交

```
test(daemon): add context compaction acceptance coverage
```

---

## Wave 并行策略

### Wave 1：契约与纯配置（3 个并行任务）

- 任务 A：1a → 1b（`visp-core`：类型/trait/指纹）
- 任务 B：4a → 4b（`visp-config`：配置节/模板加载）
- 任务 C：7a（`visp-command`：命令变体）

> A、B、C 分属不同 crate，无文件交集。

### Wave 2：纯逻辑与持久化（2 个并行任务，依赖 Wave 1-A）

- 任务 A：2a → 2b → 2c → 2d（`visp-context`）
- 任务 B：3a（`visp-db`，依赖 1b 的 trait）

### Wave 3：核心装配（串行，依赖 Wave 1-A + Wave 2）

- 任务 A：5a → 5b → 5c（`visp-core` 集成；文件与 Wave 1-A 同为 `visp-core`，必须串行）

### Wave 4：运行时（2 个并行任务，依赖 Wave 3）

- 任务 A：6a → 6b → 6c（`visp-daemon`）
- 任务 B：7b（`visp-tui`，依赖 7a）

### Wave 5：验收（串行）

- 任务 A：步骤 8 全量门禁

---

## 依赖关系总览

```
1a ──► 1b ──┬──► 3a ──────────────┐
  │         │                      │
  └──► 2a ──┴──► 5a ─► 5b ─► 5c ──┴──► 6a ─► 6b ─► 6c ──┐
      2b                                           │    │
      2c                                           │    ├──► 8
      2d                                           │    │
4a ─► 4b ──────────────────────────────► 6a ───────┘    │
7a ──────────────────────────────────► 7b ──────────────┘
```

（4a/4b 同时被 6a 摘要请求参数与模板使用；2d 依赖 4b 的 `SummaryTemplate` 类型，实施时若想彻底解耦，可让 2d 接受 `&str` 模板文本，4b 只负责加载。）

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | 3 | visp-core / visp-config / visp-command | 1a,1b,4a,4b,7a | 8+2+6+5+3 = 24 |
| 2 | 2 | visp-context / visp-db | 2a,2b,2c,2d,3a | 9+8+6+4+8 = 35 |
| 3 | 1 | visp-core | 5a,5b,5c | 10 |
| 4 | 2 | visp-daemon / visp-tui | 6a,6b,6c,7b | 10+7+6+4 = 27 |
| 5 | 1 | 全 workspace | 8 | 10 验收项 + CI 门禁 |

## 备注

- **环境**：`cargo build` 需本机 `protoc`（`visp-proto` 构建脚本）；本计划不修改 `.proto`，无需重新生成。
- **依赖新增**：`visp-core`、`visp-context` 各加 `sha2.workspace = true`；不新增其它第三方依赖。
- **截断双层**：摘要输入的 2000/4000 字符裁剪属压缩层，不要与工具层（`visp-tools/src/truncate.rs`）和上下文层（每消息 8000 字符）混用同一常量。
- **测试放置**：`visp-core`/`visp-context`/`visp-db`/`visp-config` 用 crate 内 `#[cfg(test)] #[path = "..._tests.rs"]`；daemon 集成测试放 `crates/visp-daemon/tests/`。
- **已确认不存在**：`system_tokens_override`、`CheckpointRepo`、`CompactionConfig`、任何 compaction 代码（全仓 grep 为空），均为纯新增。
- **文档同步**：完成后在 `docs/examples/daemon.example.toml` 追加 `[compaction]` 示例段，README 中文说明压缩行为（对用户透明 + 手动 `/compact`）。
- **风险点**：① `chat_stream` 只有流式接口，摘要需自行 `collect` 并处理错误帧；② prompt 组装路径有两处（真实对话 `agent_loop.rs:324` 与快照 `prompt_snapshot.rs:45`），折叠视图只应进入前者，快照仍需全量 system 文本与 hash，勿误改；③ `AgentLoopContext` 字段较多，新增 checkpoint/policy 时注意 `Default`/构造点（测试与 daemon 两侧）。

---

## 实施状态（滚动记录）

### ✅ Wave 1（已完成）

- 1a `CompactionCheckpoint` / 边界指纹：`crates/visp-core/src/compaction.rs`
- 1b `CheckpointStore` trait：同上（UPSERT 语义写进 doc comment）
- 4a `[compaction]` 配置节：`crates/visp-config`
- 4b `SummaryTemplate` 加载
- 7a `visp-command` 命令变体
- 验收：`cargo build/clippy/fmt/test --workspace` 全绿

### ✅ Wave 2（已完成）

- 2a `select_cut_point` / 2b `build_summary_input` / 2d `render_summary_prompt`：`crates/visp-context/src/compaction/`
- 2c `fold_history` **实际落在** `crates/visp-core/src/compaction/fold.rs`（而非计划的 visp-context）——`CompactionCheckpoint` 与 `Message` 都在 core，放在 core 可省一层转换与循环依赖，已接受该偏差。
- 3a schema v8 `session_checkpoint` + `CheckpointRepo`：`crates/visp-db/src/store.rs`
- 验收：全 workspace 测试绿

### ✅ Wave 3（已完成）

- 5a 恢复时 checkpoint 注入与降级：`SessionManager::start_loop`
  - 三种降级（缺失 / 指纹不匹配 / `up_to_index` 越界）均回退全量历史 + 恰好一条 WARN
  - `up_to_index == history.len()` 是合法尾部边界，不降级
- 5b `setup_iteration` 折叠视图：`fold_history` → PromptBuilder，`ctx.history` 保持全量；折叠伪消息带 `skip_context` 语义之外的保留，`skip_context` 过滤在其后执行
- 5c `system_tokens_override` 接入 `PromptBuilder::build_with_ledger`，替代 system 消息估算
- 测试：`resume_with_valid_checkpoint` / `resume_fingerprint_mismatch_falls_back` / `resume_up_to_index_out_of_range` / `resume_with_tail_checkpoint` / `skip_context_plus_checkpoint` 等 11 例
- 验收：`visp-core` 410 测试绿；workspace 全量 + clippy `-D warnings` + `fmt --check` 全绿

**遗留到 Wave 4 的注意点**

- `pending_append_tokens` 目前只在 `record_usage_anchor`（usage>0）与 `reset_usage_anchor` 中清零。压缩写入 checkpoint 后（6b/6c 触发点）**必须**调用 `reset_usage_anchor()`，否则旧锚点仍反映折叠前体积，会导致压缩在下一轮被重复触发。
- 回合内语义上暂无二次压缩：一轮内折叠视图固定（设计稿 §9 明确范围外）。
- `prompt_snapshot` 路径（`crates/visp-daemon/src/prompt_snapshot.rs`）不得使用折叠视图，仍需全量 system 文本与 md5 真值。

### ✅ Wave 4（daemon 侧已完成）

- 6a `Compactor` / `run_compaction`：`crates/visp-daemon/src/compactor.rs`
- 6b 回合起点触发与互斥：`crates/visp-daemon/src/compaction_trigger.rs`
  - 触发前按 `compute_deficit`（`safety_margin = 0`）判定，阈值 `available × trigger_ratio`
  - 成功后写入 checkpoint、装入 ctx 并调用 `reset_usage_anchor()`；失败/冷却/占用仅 WARN，不阻断回合
- 6c `/compact` 手动命令：`CoderDaemonService` 的 `handle_compact_command`，含 idle/busy/重复触发/失败帧处理
- 4a `[compaction]` 配置节：`crates/visp-config`（daemon 侧接线完成）
- 测试：`compaction_trigger_tests` / `compactor_tests` / `service_tests` 的 compact 6 例
- 验收：workspace 全量 + clippy `-D warnings` + `fmt --check` 全绿

### ✅ Wave 5（已完成）

- 7b TUI pending/transient 状态行：`crates/visp-tui`（commit `82b012d`）
- 7c 文档：`docs/examples/daemon.example.toml` 追加 `[compaction]` 示例段；README 新增「上下文压缩」小节（透明性、`/compact`、降级策略），并修正配置示例链接为 `docs/examples/daemon.example.toml`
- 8 门禁：`cargo build` / `clippy -D warnings` / `fmt --check` / `test --workspace` 全绿
- `TurnStartHook` 接线（2026-12-12 核实）：daemon 在 `crates/visp-daemon/src/main.rs:571` 通过 `Orchestrator::set_turn_start_hook` 注册 `DaemonTurnStartHook`；orchestrator 在首次 LLM 请求前调用 `hook.before_turn(&mut ctx, provider)`，主 agent 于 `crates/visp-agent/src/orchestrator.rs:726`、子 agent 于 `:1137`（子 agent 是否跳过由 `ctx.agent_kind` 在钩子内判定，见 `turn_start_hook.rs` 的 `sub_agent_is_skipped` 测试）。`compaction_trigger::maybe_compact_at_turn_start` 即该钩子的实现体，不再有「trait 未使用」的偏差。
- 文档注释已注明 `/reload` 不重建 Orchestrator（改 `[compaction]` 需重启）。

### ✅ Wave 6（2026-12-12：摘要交换回显与落库）

- 手动 `/compact` 与回合起点自动压缩都会把摘要请求的三段内容发到发起回合的 Chat 流：system prompt 与 assistant 摘要增量复用 `TextDelta`（system 首行带 `── 摘要请求 · system ──` 标题），user 摘要输入复用 `UserMessage`；不修改 `.proto`
- 自动压缩通过 `AgentLoopContext::event_publisher`（daemon 注入的事件总线出口）发布回显帧，`agent_name` 留空，仅进入当前会话流；手动路径直接写 `response_tx`
- 压缩成功后把三段写成三条 `skip_context = true` 的历史消息（system/user/assistant），落库并与内存 history 保持一致；`skip_context` 保证永不进入后续请求、不参与占用统计与切割点选择，仅通过既有 session 回放路径显示（回放时 system 段补展示标题）
- 回显失败（sink 关闭 / 发送错误 / 落库失败）只记 `debug!`/`warn!`，绝不阻断对话与压缩
- 测试：`compactor_tests`（回显顺序、sink 失败不阻断）、`compaction_integration_tests`（自动压缩落库三条且下一次请求不含）、`event_tests`（system TextDelta + UserMessage 渲染为独立两块）

### ✅ Wave 7（2026-12-12：步骤 8 验收收口）

验收用例落在 `crates/visp-daemon/src/compaction_integration_tests.rs`（进程内 `#[cfg(test)]` 模块，而非计划原定的 `crates/visp-daemon/tests/compaction_e2e.rs`）。偏差原因：端到端需要直接装配 `CompactionGuard`、`maybe_compact_at_turn_start`、`SqliteSessionStore`，走 `pub` API 的外部 `tests/` 只能间接覆盖。装配链路与真实 daemon 一致（真实 SQLite + tempdir + `start_loop`/`finish_loop` + scripted provider），未使用真实 LLM。

| # | 验收项 | 覆盖用例 |
|---|---|---|
| 1 | 200 条消息触发自动压缩，发送内容 = 摘要 + 尾部 | `end_to_end_two_hundred_messages_trigger_and_shrink`（100 turn = 200 条，occupied 2200 / available 2400 → `Compacted`，折叠视图首条为 `SUMMARY_PREFIX`） |
| 2 | 压缩后 occupied 落在 target 线内 | 同上：2200 → 720（target 线 = available×0.3 = 720；折叠视图 = 摘要 + 64 条尾部，Wave 8 起与触发线同基准） |
| 3 | 重启 resume 仍为折叠视图，TUI 回放全量 | `end_to_end_compaction_persists_and_restores_next_turn`（重开 `SqliteSessionStore` 后 `ctx.checkpoint` 恢复、`history.len()` 不变） |
| 4 | `/compact` 成功/忙碌/无内容/失败四条路径与门禁复位 | `service_tests`：`compact_idle_success_status_line` / `compact_busy_rejected` / `compact_double_rejected` / `compact_nothing_to_do` / `compact_failure_error_frame` / `compact_transient_line_not_persisted` |
| 5 | 切割点永不拆 tool 配对 | `visp-context::compaction::cut_tests`：`never_splits_tool_pair` + 确定性 LCG 随机历史（`cut_tests.rs:56`，自实现 LCG 避免新增 proptest 依赖）+ `cut_on_turn_boundary` / `respects_prev_up_to` / `expands_when_insufficient` |
| 6 | 摘要失败/超时/超长不阻断会话 | `compactor_tests`（失败/超时/超长分类）+ `end_to_end_failure_enters_cooldown`（冷却后仍继续对话） |
| 7 | 切模型（窗口变化）后 checkpoint 保留并重算预算 | `end_to_end_model_switch_recomputes_budget_keeps_checkpoint`：小窗口 200/50 首压（`up_to_index=8`）→ 切 8000/500（checkpoint 保留、available 150→7500、再触发返回 `BelowTrigger`）→ 切回小窗口 + 追加 3 回合 → 再次 `Compacted`（`up_to_index` 8→14） |
| 8 | 连续压缩成链，摘要包含前序 | `compaction_trigger_tests::chained_compaction_includes_prev` + `end_to_end_summary_prompt_contains_prefix_history`；e2e 中以第二次摘要请求 prompt 含前序摘要正文作证 |
| 9 | 全部逻辑可离线单测 | 全部用例使用 scripted provider / 真实 SQLite tempdir，无网络与真实模型 |
| 10 | 边界篡改触发回退 + 同边界 UPSERT 覆盖 | `restore`/`fold` 降级用例（缺失、指纹不符、越界）+ `upsert_same_boundary` + `migration_tolerates_leftover_snapshot_text_column` |

实测偏差（按实现行为记录，未放宽断言）：

- 折叠视图条数不是固定 5 条：`select_cut_point` 的 `target_tokens = available × target_ratio`（2400×0.3=720），取最早满足「尾部 ≤ 720」的回合边界 → `up_to_index=136`，折叠视图 65 条。`keep_recent_turns=2` 是最少保留量，不是压缩终止条件。（Wave 8 之前按窗口基准 900 → `up_to_index=120`、81 条。）
- 压缩后占用 = 720（尾部 704 + 摘要伪消息 16），恰为 `available × target_ratio`（Wave 8 起与触发线同基准）。
- 验收 7 切回小窗口后**需新增回合**才会再次越阈（压缩后占用 60 < 触发线 75），测试追加 3 个回合模拟真实续聊。
- 链式摘要证据用「摘要输入含前序摘要正文」而非 `SUMMARY_PREFIX`：`render_summary_prompt` 通过 `{prev_summary}` 渲染正文，前缀只在折叠视图拼接。

### ✅ Wave 8（2026-12-12：target 基准对齐 available + 连续压缩上限）

- **target 基准对齐 available**：`CompactionJob` 新增 `system_tokens`（system prompt 真值），`run_compaction_with_echo` 的切割目标改为 `available × target_ratio`（`available = max_context - max_output - system_tokens`），与自动触发线同基准；`available == 0` 时退回窗口基准。自动触发路径与触发判定共用同一份 system 真值；手动 `/compact` 传 `system_tokens = 0`（拿不到快照真值，目标是偏大的保守值）。
- **新增 `max_consecutive_compactions`**（默认 3，`0` = 不限制）：`CompactionSection` / `CompactionOverrides` / `CompactionPolicy` 全链路接通；`CompactionGuard::record_auto_success` 累计连续自动压缩成功次数，达上限置入一个 `failure_cooldown_turns` 冷却并清零；`record_below_trigger` 在未越线时清零计数。手动 `/compact` 不计入。
- **新增防重复压缩回归测试**：`compaction_trigger_tests::consecutive_cap_prevents_repeated_compaction`（max=1，压缩后仍越线 → 第二次 `Cooldown`）；`compactor_tests::target_basis_aligns_with_available`、`consecutive_cap_enters_cooldown_and_below_trigger_resets`、`consecutive_cap_zero_means_unlimited`；`config.rs` 默认值/项目级覆盖/`0` 合法性用例。
- 受 target 基准影响：`end_to_end_two_hundred_messages_trigger_and_shrink` 的切割点与折叠占用随之变化（old window target 900 → new available target 720），断言按新行为更新。
- **手动路径对齐 system 真值**：`handle_compact_command` 改为按 `(provider, model, cwd)` 从 `prompt_snapshot` 读取 system token 数（短生命周期打开 sqlite store；非 sqlite 驱动或查询失败回退 0），`/compact` 的目标基准与自动路径一致。

**已知待办（设计稿有、代码未落）**

1. `min_messages`（历史条数门槛）未实现：目前由触发阈值 + `select_cut_point` 返回 `None`（无可压缩量）间接规避。（`max_consecutive_compactions` 已于 Wave 8 实现。）
2. ~~target 基准不一致~~：已于 Wave 8 统一为 `available × target_ratio`。
3. ~~软性范围约束未实现~~：已实现（见 Wave 8 记录），`keep_recent_turns < 1`、`max_summary_tokens < 256`、`timeout_secs == 0`、`failure_cooldown_turns > 100` 越界时回退默认值并产生 warning。
