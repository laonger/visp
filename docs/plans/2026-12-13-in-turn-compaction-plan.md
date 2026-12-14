# Visp 工作计划：回合内上下文压缩（In-Turn Compaction）

> 设计依据：`docs/design/2026-12-13-in-turn-compaction-design.md`（已定稿）。
> 行号锚定于 2026-12-13 HEAD，执行时以符号名为准。

## 概述

按设计文档实现回合内压缩：agent loop 的 `setup_iteration` 前置触发判定 → iteration 块切割点选择 → `InTurnCompactor` 摘要 → 内存 `TurnFold` 视图串联 → 账本扣减。不持久化、不改 overflow 兜底、不改回合起点压缩。

涉及 crate：`visp-config`（配置段）、`visp-core`（类型/trait/agent loop 集成）、`visp-context`（纯逻辑：切割点 + 摘要输入）、`visp-daemon`（执行器实现 + 装配）、`visp-agent`（透传）。

依赖方向已核实：`visp-context → visp-core → visp-config`；`fold_history` 实现在 `visp-core/src/compaction/fold.rs`（visp-context 仅 re-export），turn 折叠视图扩展同样落在 visp-core。

## 步骤 1：基础类型与配置

### 1a：visp-config `[compaction.in_turn]` 配置段

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `in_turn_section_defaults` | 缺省时 8 字段全取设计 §3.4 默认值（enabled=true、0.80、3、2、2、1500、5、apply_to_sub_agents=true） |
| 2 | `in_turn_section_absent_takes_defaults` | `[compaction]` 存在但无 `in_turn` 子段 → 反序列化取默认 |
| 3 | `in_turn_invalid_ratio_rejected` | `trigger_ratio = 1.5` / `0` / 负数 → 加载期报错，不静默回退 |
| 4 | `in_turn_section_roundtrip` | serde 序列化→反序列化字段无损（持久化路径） |
| 5 | `in_turn_disabled_passthrough` | `enabled = false` 时解析出的策略子段 enabled=false |

#### 🟢 绿 — 实现
- `config.rs` 新增 `InTurnSection`（8 字段 + serde default 函数），挂到 `CompactionSection.in_turn`；校验对齐既有 `[compaction]` 主段校验位置（比例 ∈ (0,1)）。
- `docs/daemon.example.toml` 追加 `[compaction.in_turn]` 示例段。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config && cargo build --workspace`

#### 📦 提交
`feat(config): add [compaction.in_turn] section for in-turn compaction`

### 1b：visp-core 类型与 trait

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `in_turn_policy_defaults` | `CompactionPolicy::default().in_turn` 与配置默认一致（enabled=false 语义见备注 2） |
| 2 | `turn_fold_state_initial` | 初始态：`fold=None`、`compactions_done=0`、`last_failure_iteration=None`（守卫独立于折叠结果） |
| 3 | `agent_loop_context_has_turn_fields` | ctx 构造后 `turn_start_index`/`turn_fold_state`/`in_turn_compactor=None` 可用 |

#### 🟢 绿 — 实现
- `compaction.rs`：`InTurnPolicy`（设计 §3.4 全字段）加入 `CompactionPolicy.in_turn`；`TurnFold`（up_to_index/summary/summary_tokens/reclaimed_tokens）、`TurnFoldState`（fold/compactions_done/last_failure_iteration）。
- 新增 `InTurnCompactor` trait + `TurnSummaryRequest`/`TurnSummary`（设计 §4.1），`CompactionError` 复用既有类型。
- `agent.rs`：`AgentLoopContext` 新增 `turn_start_index: usize`、`turn_fold_state: TurnFoldState`、`in_turn_compactor: Option<Arc<dyn InTurnCompactor + Send + Sync>>`。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core && cargo build --workspace`

#### 📦 提交
`feat(core): add in-turn compaction types, trait and context fields`

## 步骤 2：纯逻辑层

### 2a：visp-context `select_turn_cut_point`（iteration 块切割点）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `never_splits_tool_pair` | 任意返回切割点前后，assistant(tool_calls) 与 tool 结果同在/同折叠，无孤儿 |
| 2 | `never_folds_turn_user_message` | `history[turn_start]` 永不在折叠范围（候选从 turn_start+1 起） |
| 3 | `respects_keep_recent_iterations` | 切割点之后至少保留 N 个完整块 |
| 4 | `oldest_first_minimal_fold` | 从最旧候选点扫描，取第一个满足「折叠后 ≤ available × target_ratio」的点（达标前提下折叠量最小） |
| 5 | `no_cut_when_target_unreachable` | 扫到最新候选点仍不达标 → None（不强制折叠） |
| 6 | `no_cut_without_complete_block` | 回合尚无完整块（assistant+tool 结果）→ None |
| 7 | `ephemeral_never_on_cut_point` | doom-loop 警告 / 截断续传提示（ephemeral）不落在任何切割点上（块内部） |
| 8 | `respects_prev_up_to_index` | 二次折叠：已有 `fold.up_to_index` 时候选从其后开始，累计范围正确 |

#### 🟢 绿 — 实现
- `visp-context/src/compaction/turn_cut.rs`（新文件）：iteration 块识别（assistant + 其全部 tool 结果 + 期间 ephemeral）、候选点枚举、预算校验（估算口径复用 `estimate_message_tokens`）。
- 签名对齐既有 `cut.rs::select_cut_point` 的参数风格（history、起点、保留数、target 校验、prev_up_to）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context && cargo build --workspace`

#### 📦 提交
`feat(context): add iteration-block cut point selection for in-turn compaction`

### 2b：visp-context `build_turn_summary_input`（回合段序列化）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `turn_user_request_first_and_truncated` | 本回合 user 请求原文置首并截断保护 |
| 2 | `assistant_and_tool_char_limits` | 助手文本 ≤4000、工具输出 ≤2000 字符（与既有摘要输入同常量） |
| 3 | `total_budget_oldest_first_drop` | 总量 = 摘要窗口 × 0.6，超限按最旧优先丢弃 |
| 4 | `prev_turn_summary_prepended` | 二次折叠：`prev_turn_summary` 置首并标注增量更新提示 |
| 5 | `skip_context_excluded` | `skip_context` 消息不进输入 |
| 6 | `window_zero_follows_session` | `summary_max_context_tokens = 0` 时跟随传入的会话窗口值 |

#### 🟢 绿 — 实现
- 参数化扩展 `summary_input.rs`（复用 `render_block`/`truncate_chars`/`message_content`），新增回合段入口函数；不复制既有逻辑。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context && cargo build --workspace`

#### 📦 提交
`feat(context): build turn-segment summary input for in-turn compaction`

### 2c：visp-core 折叠视图串联（checkpoint ∘ turn）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `chained_view_assembly` | 视图 = checkpoint 伪消息 + 中段 + turn 伪消息 + user 消息 + `history[up_to..]`，顺序与内容精确 |
| 2 | `turn_fold_without_checkpoint` | 无 checkpoint 时仅 turn 折叠生效 |
| 3 | `checkpoint_only_unchanged` | 仅有 checkpoint、无 turn fold → 输出与现状逐字节一致（回归） |
| 4 | `checkpoint_invalid_fallback_keeps_turn_fold` | checkpoint 指纹校验失败回退全量时，turn 折叠仍应用 |
| 5 | `skip_context_not_in_view` | `skip_context` 消息既不进摘要输入也不进视图（既有规则不变） |
| 6 | `no_fold_full_history` | 双双为 None → 原样全量（回归） |

#### 🟢 绿 — 实现
- `visp-core/src/compaction/fold.rs` 扩展：`fold_history` 增加 turn fold 参数（或新增 `fold_history_with_turn`，保留旧签名兼容既有调用方）；turn 伪消息 user 角色 + 阶段性摘要前缀。
- `visp-context/src/compaction/fold.rs` re-export 同步。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core -p visp-context && cargo build --workspace`

#### 📦 提交
`feat(core): chain turn fold into folded view assembly`

## 步骤 3：agent loop 集成

### 3a：触发判定（`setup_iteration` 前置）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `trigger_matrix_guards` | 未注入 compactor / enabled=false / iteration < min_iteration / 次数用尽 / 失败冷却中 → 均不触发 |
| 2 | `guards_active_before_first_success` | `fold=None` 时冷却与次数守卫已生效（状态独立生命周期） |
| 3 | `occupied_uses_ledger_with_reclaim` | 占用 = anchor + pending − 净回收 + summary_tokens；越线才触发 |
| 4 | `no_trigger_below_ratio` | 占用 ≤ available × 0.80 不触发 |
| 5 | `cancel_check_precedes` | 已取消时不发起摘要调用，走既有取消路径 |

#### 🟢 绿 — 实现
- `agent_loop.rs` `setup_iteration` 在取消/限制检查之后、视图组装之前插入判定；`available` 口径复用 `available_budget`（compactor.rs 同源公式在 core 侧的对应实现，见备注 3）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core`

#### 📦 提交
`feat(core): in-turn compaction trigger check in setup_iteration`

### 3b：折叠例程

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `fold_success_updates_state` | 成功后 `fold=Some`、`compactions_done+=1`、视图下一 iteration 生效 |
| 2 | `failure_enters_cooldown` | trait 返回 Err → 放弃、`last_failure_iteration` 记录、冷却 N 个 iteration、回合继续 |
| 3 | `no_cut_point_aborts` | 切割点 None → 放弃，仅 debug 日志，不调 trait |
| 4 | `second_fold_chains_prev_summary` | 二次折叠摘要输入含上一份回合摘要；`reclaimed_tokens` 为累计值；视图只有一份最新伪消息 |
| 5 | `history_and_db_unchanged` | 折叠前后 `ctx.history` 与落库消息不变（临时性验收） |
| 6 | `sub_agent_turn_start_zero` | 子 agent `turn_start_index=0`，初始 prompt 永不折叠；`apply_to_sub_agents=false` 时整体跳过 |
| 7 | `cancel_during_summary` | 摘要调用中取消 → 立即失败返回，不写任何状态 |

#### 🟢 绿 — 实现
- `agent_loop.rs` 折叠例程：select → build input → `in_turn_compactor.summarize` → 校验 → `TurnFold` 构造 → 状态更新；执行期间不持有跨 await 锁。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core`

#### 📦 提交
`feat(core): in-turn fold routine with chained summary and cooldown`

### 3c：账本扣减

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `deduct_pending_first_then_anchor` | 有锚点：先扣 pending，不足部分扣锚点，总计 = 净回收量 |
| 2 | `no_anchor_no_deduction` | 无锚点：按折叠后视图整段估算，不扣减、不重复扣 |
| 3 | `second_fold_net_change` | 二次折叠净变化 = −新增折叠量 + (S2 − S1)，旧摘要占用被替换 |
| 4 | `can_retrigger_after_deduction` | 扣减后仍越线 → 下一 iteration 可再触发，受 max_per_turn 收敛 |

#### 🟢 绿 — 实现
- 折叠成功后按 §5.4 规则调整 `anchor_prompt_tokens`/`pending_append_tokens`；下一次成功响应后锚点自校准消除误差（既有 `record_usage_anchor` 不改）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core`

#### 📦 提交
`feat(core): ledger deduction after in-turn fold`

## 步骤 4：daemon 实现与装配

### 4a：`DaemonInTurnCompactor`

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `summarize_returns_text_and_usage` | 合格输出 → `TurnSummary{text, input_tokens, output_tokens}` |
| 2 | `invalid_output_retries_once` | 空/超限输出 → 更严长度约束重试一次；仍失败 → Err |
| 3 | `timeout_and_cancel_are_errors` | 超时（复用 `[compaction] timeout_secs`）与取消（会话 CancellationToken）→ Err，回合侧放弃 |
| 4 | `no_tools_no_rules_nonstream` | 请求约束：temperature=0、无工具、无项目规则、非流式 |

#### 🟢 绿 — 实现
- `visp-daemon` 新增实现：复用 `compactor.rs` 的 provider 调用、输出校验、`DEFAULT_SUMMARY_TEMPLATE` 渲染例程（`prev_summary` 传回合内上一份摘要）；不复制逻辑。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon`

#### 📦 提交
`feat(daemon): implement InTurnCompactor executor`

### 4b：配置贯通与装配注入

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `policy_from_section_maps_in_turn` | `CompactionSection.in_turn` → `CompactionPolicy.in_turn` 全字段映射 |
| 2 | `not_injected_skips_silently` | 未注入时回合内压缩整体跳过，回合起点压缩不受影响 |
| 3 | `sub_agent_toggle_both_ways` | `apply_to_sub_agents` 两种取值下子 agent 行为正确（判定在 core 内按 `agent_kind`） |
| 4 | `example_toml_parses` | `docs/daemon.example.toml` 可加载且字段齐全 |

#### 🟢 绿 — 实现
- `compactor.rs` `policy_from_section` 扩展映射。
- `orchestrator.rs` 两处 `start_loop_*` 调用点（主 agent ≈:585、子 agent ≈:979）透传 compactor；`main.rs` 装配注入（与 `TurnStartHook` 注入点相邻）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon -p visp-agent && cargo build --workspace`

#### 📦 提交
`feat(daemon): wire in-turn compactor through orchestrator and config`

## 步骤 5：端到端验收与门禁

#### 🔴 红 — 测试（对齐设计 §9 验收标准）
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `e2e_long_turn_folds` | 长回合模拟：越线后下一请求视图含回合伪消息、被折叠消息不再发送、history/DB 不变 |
| 2 | `e2e_pair_integrity` | 任意切割点无孤儿 tool 结果；ephemeral 不落切割点 |
| 3 | `e2e_ledger_consistency` | 有/无锚点两路径占用测量公式正确；守卫各自生效 |
| 4 | `e2e_checkpoint_chaining` | checkpoint 存在时两段折叠正确拼接；指纹失败回退时 turn 折叠仍生效；回合结束无残留 |
| 5 | `e2e_disabled_byte_identical` | `enabled=false` 时行为与现状一致 |

#### 🟢 绿 — 实现
- 集成测试补齐（主要落 `visp-core` agent_loop 集成测试与 `visp-daemon` service 测试，沿用既有测试基建）。

#### 🧪 测试 → 🔍 类型检查（CI 等价门禁）
```
cargo build --workspace
cargo clippy --workspace -- -D warnings
cargo fmt -- --check
cargo test --workspace
```

#### 📦 提交
`test: end-to-end acceptance for in-turn compaction`

## Wave 并行策略

### Wave 1：基础（2 个并行任务）
- 任务 A：1a（visp-config 配置段）
- 任务 B：1b（visp-core 类型与 trait）

### Wave 2：纯逻辑（2 个并行任务）
- 任务 A：2a → 2b（visp-context，同 crate 串行避免文件冲突）
- 任务 B：2c（visp-core 折叠视图，依赖 1b 的 TurnFold 类型）

### Wave 3：agent loop 集成（1 个串行任务）
- 任务 A：3a → 3b → 3c（依赖 Wave 1 全部 + Wave 2 全部）

### Wave 4：daemon 与装配（1 个串行任务）
- 任务 A：4a → 4b（依赖 1a、1b、3）

### Wave 5：验收（1 个任务）
- 任务 A：步骤 5（依赖全部）

## 依赖关系总览

```
1a(config) ─────────────┐
1b(core types) ──► 2c(core fold view) ──┐
                    2a/2b(context) ─────┼─► 3a→3b→3c(loop) ─► 4a→4b(daemon+wiring) ─► 5(e2e)
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|---|---|---|---|---|
| 1 | 2 | visp-config / visp-core | 1a / 1b | 5 + 3 |
| 2 | 2 | visp-context / visp-core | 2a+2b / 2c | 8 + 6 / 6 |
| 3 | 1 | visp-core | 3a+3b+3c | 5 + 7 + 4 |
| 4 | 1 | visp-daemon (+visp-agent) | 4a+4b | 4 + 4 |
| 5 | 1 | 集成 | 5 | 5 |

## 备注

1. **行号以符号名为准**：设计文档行号锚定 2026-12-13 HEAD，近期提交可能造成偏移；执行时按符号检索。
2. **默认值语义**：`InTurnPolicy` 的 Rust `Default` 与配置缺省值可能不同（配置层 enabled 缺省 true，core `CompactionPolicy::default()` 现为 enabled=false——保持既有「策略默认关、配置层默认开」的模式），1b 测试以此为准。
3. **预算公式同源**：core 侧触发判定需要的 `available` 计算与 daemon `compactor.rs::available_budget`（本次修复引入）同口径；core 不依赖 daemon，需在 core 侧落同公式（或上移到 visp-core 供两处复用——执行时择优，倾向上移）。
4. **protoc 依赖**：构建前提，缺 protoc 时 `cargo build` 失败。
5. **生成代码不手改**：本设计不触碰 `.proto`，预期无需重生成。
6. **既有行为不变**：子 agent 跳过 `TurnStartHook::before_turn`、`/compact` 语义、overflow 兜底、回合起点压缩全部不动。
7. **一个子步骤 = 一个 commit**；每个子步骤完成后 workspace 可编译、相关测试可过。
