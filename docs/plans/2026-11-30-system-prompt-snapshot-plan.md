# 工作计划：System Prompt 快照持久化

设计文档：`docs/design/2026-11-30-system-prompt-snapshot-design.md`（已定稿）

## 概述

实现 system prompt 快照功能：visp-core 提供纯拼接能力（复用真实发送路径），visp-agent 提取追加段公共方法，visp-db 新增 `prompt_snapshot` 表（migration v7），daemon 在启动与模型切换时计算 SHA-256 并按 `[provider]/[model]/[cwd]` upsert。

关键实现事实（已核实）：
- `PromptBuilder::build`（`prompt.rs:56`）与 `render_tool_guide`（`agent_loop.rs:264`）均为公共函数，快照可直接组合，无需大改 agent_loop
- `CoderDaemonService` 持有 `tool_registry`/`rule_engine`/`session_mgr`/`default_llm_config`（`service.rs:105-118`）；agent registry 经 `reload_core` 可达
- `SqliteSessionStore` 持 `Mutex<Connection>`，repo 为静态方法收 `&Connection`（`store.rs:13`，`session_repo.rs:12`）；时间戳为 INTEGER 毫秒
- migration 模式：`Migrator::VERSION` + 幂等 `CREATE TABLE IF NOT EXISTS`（`schema.rs:5`，当前 VERSION=6）
- `sha2` 依赖加入 `visp-daemon`（编排层计算哈希，visp-core/db 不需要）

## 步骤 1：visp-core 快照构建能力

### 1a：SystemPromptSnapshot 构建函数

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | snapshot_matches_manual_composition | `build_system_snapshot` 输出的 system_content 与手工组合（template + tool_guide → `PromptBuilder::build`，空 history）取 messages[0] 一致 |
| 2 | snapshot_fixed_date | system_content 含 `Date: 2000-01-01`（固定占位日期） |
| 3 | snapshot_tools_json | 有工具时 tools_json 为 `definitions()` 的 JSON 序列化，且两次调用结果完全相同（顺序稳定） |
| 4 | snapshot_no_tools | `use_tool = false` 的 registry → tools_json 为空串 |
| 5 | snapshot_contains_rules | rules 非空时 system_content 含 rules 内容与 `## Instructions` 段 |

#### 🟢 绿 — 实现
- 新增 `visp-core/src/prompt_snapshot.rs`：
  - `pub struct SystemPromptSnapshot { pub system_content: String, pub tools_json: String }`
  - `pub fn build_system_snapshot(system_template, rules, tool_registry, working_dir, agent_kind, max_context_tokens, output_tokens, trimmer) -> SystemPromptSnapshot`
  - 内部：固定日期常量 `SNAPSHOT_DATE = "2000-01-01"`；`enriched = template + render_tool_guide(registry)`（与 `agent_loop.rs:264-272` 同序）；`PromptBuilder::build(..., 空history, SNAPSHOT_DATE, ...)` 取 messages[0].content；tools_json = `serde_json::to_string(&tool_registry.definitions())`（`use_tool=false` 时为空串）
- `lib.rs` 导出模块

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings`

#### ♻️ 重构
无（新模块，agent_loop 不改动——共用已由公共函数组合达成）

#### 📦 提交
`feat(core): add build_system_snapshot for system prompt capture`

---

### 1b：visp-agent 追加段公共方法

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | appendix_agent_prompt | 有 agent_def.system_prompt 时输出含该 prompt |
| 2 | appendix_subagent_guide | registry 有 sub-agents 时输出含 `## Delegation Guidelines` 与各 agent 名 |
| 3 | appendix_empty | agent prompt 为空且无 sub-agents → 输出空串 |
| 4 | orchestrator_append_regression | 现有 start_loop 追加行为回归（追加内容与提取前一致） |

#### 🟢 绿 — 实现
- 在 `orchestrator.rs` 提取 `pub fn build_agent_prompt_appendix(registry: &AgentRegistry, agent_def: &AgentDefinition) -> String`：agent_def.system_prompt + `build_subagent_prompt(registry)`（无图片变体，即现有 `orchestrator.rs:135-156` 逻辑）
- `start_loop` 后的追加（`orchestrator.rs:573-597`）改为调用该函数（单次 `append_system_prompt_template`；非空才 append，保持"失败仅 warn"语义）
- sub-agent spawn 路径（`orchestrator.rs:917-928`）如适用同样改用

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-agent && cargo clippy -p visp-agent -- -D warnings`

#### ♻️ 重构
确认 `build_subagent_prompt` 仅被新函数调用后可私有化

#### 📦 提交
`refactor(agent): extract agent prompt appendix builder`

---

## 步骤 2：visp-db prompt_snapshot 表与 repo

### 2a：migration v6→v7

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | migration_creates_prompt_snapshot | 新库迁移后 `prompt_snapshot` 表存在，列齐全 |
| 2 | migration_preserves_v6_data | 预置 v6 数据（session/message）→ 迁移 → 数据保留 |
| 3 | migration_idempotent | `Migrator::run` 重复调用不报错、不重复建表 |
| 4 | unique_key_constraint | 同 (provider, model, cwd) 重复插入报约束错误 |

#### 🟢 绿 — 实现
- `schema.rs`：`VERSION = 7`；新增 `CREATE_PROMPT_SNAPSHOT`（id INTEGER PK AUTOINCREMENT, provider TEXT NOT NULL, model TEXT NOT NULL, cwd TEXT NOT NULL, prompt_text TEXT NOT NULL, hash TEXT NOT NULL, tokens INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, UNIQUE(provider, model, cwd)）
- 纳入现有迁移事务与幂等模式

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo clippy -p visp-db -- -D warnings`

#### 📦 提交
`feat(db): add prompt_snapshot table (migration v7)`

### 2b：PromptSnapshotRepo 与 store 方法

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | upsert_inserts_new | 新 key → insert，created_at == updated_at |
| 2 | upsert_noop_on_same_hash | 同 key 同 hash → 不写入（updated_at 不变） |
| 3 | upsert_updates_on_hash_change | 同 key 不同 hash → prompt_text/hash/updated_at 更新，created_at 不变 |
| 4 | get_by_key | 命中返回记录，未命中返回 None |
| 5 | store_roundtrip | `SqliteSessionStore::upsert_prompt_snapshot` / `get_prompt_snapshot` 走通（内存库） |

#### 🟢 绿 — 实现
- 新增 `prompt_snapshot_repo.rs`（对齐 `session_repo.rs` 静态方法模式）：`get_by_key(conn, provider, model, cwd)`、`upsert(conn, record) -> Result<UpsertOutcome>`（outcome 区分 Inserted/Updated/Unchanged，便于 daemon 日志）
- `store.rs` 增加两个包装方法（锁 conn → repo）
- `lib.rs` 导出

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo clippy -p visp-db -- -D warnings`

#### ♻️ 重构
无

#### 📦 提交
`feat(db): add PromptSnapshotRepo with hash-based upsert`

---

## 步骤 3：daemon 编排与触发点

### 3a：快照捕获函数（daemon 侧）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | capture_writes_record | 组装依赖（内存 store、registry、rules、agent appendix）→ capture → DB 出现记录，hash 为 prompt_text 的 SHA-256 hex |
| 2 | capture_twice_same_content | 内容不变二次 capture → Unchanged，updated_at 不变 |
| 3 | capture_updates_on_change | rules 变化后 capture → Updated，created_at 不变 |
| 4 | capture_key_fields | 记录的 provider/model/cwd 与输入 LlmConfig、工作目录一致 |

#### 🟢 绿 — 实现
- `visp-daemon` 新增 `prompt_snapshot.rs`：
  - `pub struct SnapshotDeps { tool_registry, rule_engine, agent_appendix: String, store: Arc<SqliteSessionStore>, working_dir: PathBuf }`
  - `pub fn capture_and_upsert(deps, llm: &LlmConfig) -> anyhow::Result<()>`：template = `default_llm_config` 对应基础模板 + agent_appendix → `build_system_snapshot` → SHA-256 hex（`sha2` crate）→ `store.upsert_prompt_snapshot`
  - 失败仅 `tracing::warn`，不影响主流程（旁路观测语义）
- `Cargo.toml` 加 `sha2`

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon prompt_snapshot && cargo clippy -p visp-daemon -- -D warnings`

#### 📦 提交
`feat(daemon): add prompt snapshot capture and upsert`

### 3b：启动触发点（main.rs）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | capture_called_with_default_config | 单测验证 capture 函数在默认 LlmConfig 下产出正确 key（3a 已覆盖函数本身；此处验证装配参数：appendix 来自 agent registry 主 agent、cwd 为 daemon 工作目录） |

#### 🟢 绿 — 实现
- `main.rs` 在 ToolRegistry/RuleEngine/store/agent registry 就绪后（现有步骤 7 之后）调用 `capture_and_upsert(default_llm_config)`
- appendix：经 `build_agent_prompt_appendix(registry, 主agent_def)` 生成

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon -- -D warnings`

#### ♻️ 重构
无

#### 📦 提交
`feat(daemon): capture prompt snapshot on startup`

### 3c：模型切换触发点（service.rs）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | config_update_captures_snapshot | `ConfigUpdate` 成功后 DB 中对应 (provider, model, cwd) 记录存在/更新（复用现有 `make_service_with_core` 测试基建 + 内存 store） |
| 2 | config_update_failure_no_capture | `update_config` 失败路径不触发 capture |
| 3 | regression_config_update | 现有 ConfigUpdate 行为回归 |

#### 🟢 绿 — 实现
- `service.rs` `ConfigUpdate` 分支（`service.rs:692` 附近）：`session_mgr.update_config` 返回 Ok 后，用更新后的 LlmConfig 调用 `capture_and_upsert`（service 已持有 tool_registry/rule_engine/store；appendix 经 reload_core 的 agent_registry 生成）
- 失败仅 warn，不影响 gRPC 响应

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon -- -D warnings`

#### ♻️ 重构
如 3b/3c 的 appendix 获取逻辑重复，提取小工具函数

#### 📦 提交
`feat(daemon): capture prompt snapshot on model switch`

---

## 步骤 4：验证与收尾

### 4a：全量门禁 + 手动验收

- `cargo build --workspace && cargo clippy --workspace -- -D warnings && cargo fmt -- --check && cargo test --workspace`
- 手动验收（对照设计验收标准 1-3）：启动 `cargo run -p visp-daemon`，检查 SQLite `prompt_snapshot` 记录；二次启动无写入；修改 `.visp/rules` 后重启验证 updated_at 变化、created_at 不变

#### 📦 提交
`docs: record known limitations for prompt snapshot`

### 4b：TODO 文档

记录已知限制（设计"不做什么"部分）：has_images 会话偏差、tokens 二期、sub-agent 不快照、历史版本不保留。写入 `docs/design/2026-11-30-system-prompt-snapshot-design.md` 附注或独立 TODO 段。

---

## 步骤 5（追加需求）：config reload 触发 prompt 快照

### 背景（已核实）
- reload 两条路径汇聚于 `ReloadCore::execute_domains`（`reload.rs:135`）：显式 `/reload` gRPC（`service.rs:1073` → `reload_all`）与文件监听自动 reload（`watch.rs:320` `CoreReloadExecutor` → `reload_domains`）
- reload 可变组件：RuleEngine（`reload.rs:188`）、SkillTool（`:211`）、AgentRegistry ArcSwap（`:240`）——均影响 system prompt 内容
- ReloadCore 持有 rule_engine/tool_registry/agent_registry，但无 daemon_config/LlmConfig/store

### 方案
- 新增 `SnapshotTracker`（进程内 `Arc<Mutex<HashMap<(provider, model, cwd), LlmConfig>>>`）：启动与 ConfigUpdate 捕获时注册；reload 后对全部已注册配置逐个重捕
- `ReloadCore` 增加可选 post-reload 钩子（`Mutex<Option<Arc<dyn Fn(...) + Send + Sync>>>`），`execute_domains` 完成后若有任一 `ReloadItem.success == true` 则调用，钩子收 reload 后的 rule_engine/tool_registry/agent_registry 引用
- main.rs 装配钩子闭包（捕获 daemon_config + tracker + cwd）；`SnapshotCapture`（service.rs）捕获成功时向 tracker 注册

### 5a：SnapshotTracker + ReloadCore 钩子

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | tracker_register_and_iterate | 注册/去重（同 key 覆盖）/迭代返回全部 |
| 2 | reload_hook_fires_on_success | rules 变化后 reload → 钩子被调用且收到最新 registry |
| 3 | reload_hook_skipped_on_no_change | 内容无变化的 reload → 钩子不调用 |
| 4 | reload_updates_snapshot | 集成：临时 sqlite + ReloadCore → 修改 rules → reload → prompt_snapshot 的 hash/updated_at 更新、created_at 不变 |

#### 🟢 绿 — 实现
- `prompt_snapshot.rs`：`SnapshotTracker`（register / iter）；`SnapshotTracker::capture_all(store_open_fn, deps...)` 或由钩子闭包驱动
- `reload.rs`：`ReloadCore` 增加 `snapshot_hook` 字段 + `with_snapshot_hook`；`execute_domains` 尾部按 success 触发
- `main.rs`：装配钩子（闭包内开短生命周期 store、遍历 tracker 调 `capture_for_config`，失败仅 warn）

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon --all-targets -- -D warnings && cargo fmt -p visp-daemon`

#### 📦 提交
`feat(daemon): capture prompt snapshot after config reload`

### 5b：ConfigUpdate 捕获时注册 tracker

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | config_update_registers_tracker | ConfigUpdate 捕获成功后 tracker 含该 (provider, model, cwd) → LlmConfig |
| 2 | reload_after_model_switch | 切换模型后 reload → 两个 key（默认 + 切换后）的快照都更新 |

#### 🟢 绿 — 实现
- `SnapshotCapture` 增加 tracker 字段，`capture` 成功后 `register`
- main.rs 启动捕获同样注册

#### 🧪 测试 → 🔍 类型检查
同 5a

#### 📦 提交
`feat(daemon): track captured LlmConfigs for reload re-capture`

---

## Wave 并行策略

### Wave 1：基础能力（3 个并行任务，跨 crate 无文件冲突）
- 任务 A（visp-core）：1a
- 任务 B（visp-agent）：1b
- 任务 C（visp-db）：2a → 2b（同 crate 串行）

### Wave 2：daemon 编排（串行）
- 任务 A（visp-daemon）：3a（依赖 Wave 1 全部产物）

### Wave 3：触发点（2 个并行任务，main.rs 与 service.rs 不同文件）
- 任务 A：3b（main.rs）
- 任务 B：3c（service.rs）

### Wave 4：收尾（串行）
- 4a → 4b

## 依赖关系总览

```
1a (core) ─────────────┐
1b (agent) ────────────┼──> 3a (daemon capture) ──> 3b (main.rs)   ──┐
2a→2b (db) ────────────┘                           └> 3c (service.rs) ─┴─> 4a ─> 4b
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | 3 | visp-core / visp-agent / visp-db | 1a, 1b, 2a+2b | 5 + 4 + 4 + 5 |
| 2 | 1 | visp-daemon | 3a | 4 |
| 3 | 2 | visp-daemon | 3b, 3c | 1 + 3 |
| 4 | 1 | workspace | 4a/4b | CI 门禁 + 手动验收 |

## 备注

- **protoc 前置**：本机需已装 protoc，否则 workspace 构建失败
- **时间戳**：沿用 INTEGER 毫秒（`chrono::Utc::now().timestamp_millis()`），与 session/message 表一致
- **失败语义**：快照是旁路观测，所有 capture 失败仅 `tracing::warn`，绝不阻塞启动或 ConfigUpdate 响应
- **`use_tool=false`**：tools_json 为空串，快照仅含 system content
- **soft-limit 后缀不进快照**：那是迭代中动态追加的，快照只反映基础形态
- **回归风险最低点**：agent_loop 真实路径零改动（1a 纯新增）；1b 是唯一的既有行为重构，靠用例 4 回归保护

---

## 步骤 6（追加需求）：token 计数——捕获时向 LLM 发探测请求

### 语义
- 仅在快照将写入 DB（Inserted/Updated）时调用 LLM；Unchanged 跳过（先 get 比对 hash）
- 请求：`[Message::system(prompt_text), Message::user("1+1=?")]`，tools=&[]，取 `ChatEvent::UsageInfo.input_tokens`（含 "1+1=?" 几个 token 的开销，忽略）
- provider 解析：`resolve_snapshot_provider(daemon_config, llm)`——按 `llm.model_key`（`matches_key`）反查 `LlmModelConfig`，回退 provider+model 匹配；找不到或 `create_llm_provider` 失败 → tokens=NULL
- 失败/超时（30s，`tokio::time::timeout`）→ tokens=NULL 照常 upsert，仅 warn
- 全链路 async 化：`capture_for_config` → async；`ReloadHook` → async（内部 `tokio::spawn` + await JoinHandle，天然 panic 隔离）

### 测试
| # | 用例 | 描述 |
|---|---|---|
| 1 | capture_records_token_usage | MockProvider 返回 UsageInfo(input_tokens=123) → DB tokens=123 |
| 2 | capture_llm_failure_tokens_null | provider 报错 → 快照照常写入，tokens=NULL |
| 3 | unchanged_skips_llm_call | hash 相同 → 不调用 provider（Mock 记录调用次数=0） |
| 4 | resolve_snapshot_provider | model_key 命中 / provider+model 回退 / 未配置返回 None |
| 5 | 回归 | 既有 snapshot/reload/service 测试全绿（签名 async 化后适配） |

### 提交
`feat(daemon): record prompt token usage via probe LLM call`

---

## 步骤 7（追加需求）：快照捕获异步化（fire-and-forget）

### 背景
步骤 6 后捕获含 LLM 探测（最长 30s），三条路径（启动 8.7.6 / ConfigUpdate / reload 钩子）都 await，会阻塞启动与响应。快照是旁路观测，不应阻塞任何主流程。

### 方案
- 新增 `spawn_snapshot_capture(...) -> tokio::task::JoinHandle<()>` 包装：内部先取共享 `tokio::sync::Mutex` 捕获锁（序列化并发捕获，避免 SQLite 写竞争）再执行 async 捕获
- 三条调用路径改为 spawn + detach（drop JoinHandle）；reload 钩子的 `tokio::spawn` + await JoinHandle（panic 隔离）改为 spawn + detach——tokio task panic 天然不外泄，无需 await
- 测试确定性：helper 返回 JoinHandle，测试中 `.await`；reload 钩子测试改为轮询 DB（带超时）

### 测试
| # | 用例 | 描述 |
|---|---|---|
| 1 | spawn_capture_awaitable | helper 返回 JoinHandle，await 后 DB 已写入 |
| 2 | concurrent_captures_serialized | 两个并发捕获任务 → 捕获锁保证顺序执行，DB 状态一致 |
| 3 | 回归 | reload 钩子测试改轮询；启动/ConfigUpdate 路径不再 await（编译期保证） |

### 提交
`refactor(daemon): run prompt snapshot capture in background task`
