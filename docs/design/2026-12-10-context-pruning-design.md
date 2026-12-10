# Visp 上下文剪裁（Context Pruning）详细设计

> 依据：`docs/learn/visp-context-pruning-design.md`（剪裁机制研究稿）
> 前置：`docs/design/2026-06-10-visp-design-context-management-phase1.md`（token 计数与裁剪）、`phase2.md`（visp-context crate 拆分，已实现）
>
> 行号锚定：本文引用的代码行号锚定于 commit `ae456e6`（history 入口收敛完成后）。后续代码变更会使行号漂移，以函数名/符号为准。

## 1. 目标

取代现有轮次丢弃（HEAD/MIDDLE/TAIL 整轮裁剪，**废弃**），保留工具输出截断，新增**基于确定性规则的剪裁层**：利用工具语义、资源版本和工作区 revision 识别「已失效 / 被覆盖 / 完全重复」的上下文条目，在接近预算时集中将其正文替换为占位符，从而在不丢失对话结构（tool_call 配对完整）的前提下回收 token。

一句话：**事件驱动标记失效（立即、只改索引）+ 延迟集中剪裁（达到阈值才改 prompt 内容），剪裁以原地占位符替换实现（配对结构不变，见 §1.2 history 语义修订）。**

### 1.1 与现有机制的关系

| 机制 | 现状 | 本设计 |
|---|---|---|
| 轮次裁剪（HEAD/MIDDLE/TAIL） | `DefaultContextTrimmer`，按整轮丢弃 | **废弃**，由本设计剪裁层取代（见下方分工原则） |
| 工具输出截断 | prompt 侧 8000 字符（visp-context）+ 工具侧 100KB（visp-tools） | 保留不动，剪裁收益按 prompt 可见大小计算 |
| token 估算 | `estimated_tokens` 预计算 + `for_prompt` 版本 | 复用，剪裁决策全部使用 `for_prompt` 口径 |
| 剪裁（内容替换） | 不存在 | 本设计新增，成为**唯一的主动上下文管理机制** |

分工原则：**剪裁层是唯一的主动上下文管理机制**（原地占位符替换，轮次结构不变）。轮次裁剪废弃后，剪裁层不再有主动兜底——剪完仍超预算时由 `LlmError::ContextOverflow` 强制剪裁 + 重试一次做最后防线（§5.4.2），最终兜底由后续的**上下文压缩**（compaction，独立设计）承担。工具输出截断与剪裁层串行执行，先剪裁后截断。

### 1.2 与前置设计的关系（实施顺序）

本设计**不是独立实施**，叠加在一项前置设计之上，并已并入另一份设计（现已废弃）的全部有效机制：

| 顺序 | 设计 | 为本设计提供的前提 |
|---|---|---|
| 1 | `2026-12-06-history-commit-entry-refactor-design.md` | history 写入收敛为 `commit_message()`（12 处业务消息）+ `push_ephemeral()`（2 处 steering）两个入口——本设计的 `message_id` 分配与占用记账必须挂在这两个入口上，禁止旁路。**✅ 该重构的步骤 2-4 已全部完成**（步骤 3 残项 + 步骤 4 于 `ae456e6` 完成，见 §5.4.1 前置迁移完成记录），本设计可直接实施 |
| 2 | 本设计（剪裁） | 占用账本、发送前检查、trait 演进、ContextOverflow 兜底与内容级剪裁层 |

原 `2026-12-01-usage-anchored-context-trim-design.md`（真实 usage 锚定）**已废弃并入本设计**，其机制由本设计自包含承担（§5.4.1 / §5.4.2）：

- **占用账本**：真实 usage 锚点 `R_N`（input + cache_read + cache_creation）+ 追加量计数器 `pending`，自校准；剪裁 trigger 判断的 `occupied` 优先取 `锚点 + 计数器`（真实口径），锚点缺失（无 usage / 刚切换模型 / 刚恢复）时回退整段 `for_prompt` 估算，不另建第二套占用计算。
- **预算线**：`预算线 = available − headroom`，`headroom = max(available × 10%, 2500)`；不单独定义 system_overhead 扣减项（锚点已含 system；估算回退路径由结构化入参中的 system tokens 覆盖）。
- **`ContextTrimmer` trait 演进**：入参演进为结构化参数（history + 锚点 + 计数器 + system tokens + 预算参数），由本设计承担（§5.4.2）。
- **history 语义**：history 是「可变、单调收缩」的账本（物理删除），本设计放弃「原始历史不可变、副本替换」的原假设，占位符替换与物理删除同层级，为**原地替换 + 计数器同步记账**（见 §5.4）。
- **`LlmError::ContextOverflow` 错误驱动兜底**：最后防线（§5.4.2）。

## 2. 现状与约束（代码事实）

设计必须贴合以下已确认的代码事实：

| 事实 | 位置 | 影响 |
|---|---|---|
| `Message` 无稳定消息 id | `visp-core/src/message.rs:59` | 索引需要稳定 key，需新增字段 |
| tool 结果消息不带工具名 | 工具名只在 assistant 的 `ToolCallRequest.name` 上 | 按工具类型剪裁需新增字段或回查 |
| `Session.history: Vec<Message>` 启动时 move 进 `AgentLoopContext.history` | `session.rs:41`、`agent.rs:411` | 索引生命周期 = 单次 agent loop |
| `ContextTrimmer::trim(&self, &[Message], ...) -> Vec<Message>` 只读历史、返回克隆子集 | `visp-core/src/context.rs:31` | 剪裁替换基于此入口实现；trait 签名演进为结构化入参（锚点 + 计数器 + system tokens），由本设计承担（§1.2、§5.4.2） |
| 工具结果在 `execute_tool_calls` 完成处理点有 `tool_name`/`call_id`/`content` | `agent_loop.rs:1688-1690` | 索引更新的最佳挂接点 |
| `commit_message` 是所有消息入历史的统一出口 | `agent_loop.rs:178-207` | 消息 id 分配点 |
| 无文件变更事件源：watch.rs 只监听配置类文件，不监听源码 | `daemon/watch.rs:84-137` | V1 外部编辑不可检测，revision 只能由工具行为驱动 |
| 无压缩（compaction）实现 | — | 压缩不在本期范围 |
| trimmer 由 daemon 全局共享一个实例 | `daemon/main.rs` 装配 | 索引必须 per-loop，不能挂在全局 trimmer 上 |

## 3. 模块划分

```
visp-core        （小改）Message 新增字段；AgentLoopContext 新增索引句柄；
                         agent loop 维护锚点与追加量计数器（消息入 history 时同步记账，§5.4.1）；
                         LlmError 新增 ContextOverflow 变体（LlmError 定义于 visp-core/src/error.rs:27）
visp-context     （主要改动）索引、事件、剪裁引擎、策略、包装 trimmer
visp-config      （小改）PruningConfig 定义
visp-daemon      （小改）装配：读取配置、构造 per-loop 剪裁 trimmer；注入真实 system token 数（prompt 快照）
visp-llm         （小改）classify_api_error 共享判定（§5.4.2；ContextOverflow 变体加在 visp-core，见上）
```

### 3.1 visp-context 新增模块结构

```
crates/visp-context/src/
├── lib.rs          # 现有 DefaultContextTrimmer + 新增 PruningTrimmer 包装
├── index.rs        # ContextEntry / ContextKind / ContextStatus / ResourceRef / ContextIndex
├── event.rs        # ContextEvent 定义 + 索引更新规则（事件 → 状态标记）
└── pruning.rs      # PruningStrategy trait、三个 V1 策略、引擎（评估/should_apply/生成计划）
```

### 3.2 各模块职责

| 模块 | 职责 |
|---|---|
| `index.rs` | 维护上下文条目元数据与三个索引（路径→版本、路径→条目、指纹→条目）；提供快照查询 |
| `event.rs` | 定义 `ContextEvent`；实现「事件到达 → 立即标记 Stale/Superseded/revision 递增」的规则 |
| `pruning.rs` | 从快照中按策略产出候选；检查保护规则；估算收益；生成剪裁计划 |
| `lib.rs` (PruningTrimmer) | 实现 `ContextTrimmer` trait 的包装器：构建请求时执行「评估 → 应用 → 占位符替换 → 委托内部 DefaultContextTrimmer 做预算裁剪」 |

## 4. 核心类型设计

### 4.1 ContextEntry（索引条目）

| 字段 | 类型 | 说明 |
|---|---|---|
| `entry_id` | u64 | 索引内自增，与 `Message.message_id` 一一对应 |
| `kind` | ContextKind | 条目类别，决定适用哪些策略 |
| `token_count` | u32 | prompt 可见口径的 token 估算（`for_prompt`） |
| `created_at` | u64 | Unix ms |
| `last_accessed_at` | u64 | 最近一次进入构建请求的时间 |
| `created_revision` | u64 | 创建时的工作区 revision |
| `resources` | Vec\<ResourceRef\> | 引用的资源（路径/版本/行范围） |
| `fingerprint` | Option\<u64\> | 查询类条目的去重指纹 |
| `status` | ContextStatus | Active / Stale / Superseded / Pruned |
| `superseded_by` | Option\<u64\> | 被哪个条目覆盖（用于占位符文案） |
| `pinned` | bool | V1 恒为 false，字段预留 |

ContextKind（V1 范围）：`FileRead`、`SearchResult`（grep/glob）、`DirectoryListing`、`CommandOutput`（bash，含 git diff/status）、`FetchResult`。UserMessage / AssistantMessage / SystemPrompt **不入索引**（V1 永不剪裁）。

ContextStatus 语义：

| 状态 | 含义 | 可剪裁 |
|---|---|---|
| Active | 引用资源仍有效 | 否 |
| Stale | 引用的资源版本已变化，内容可能过期 | 是（候选） |
| Superseded | 已有新条目完整替代其内容 | 是（候选，优先级最高） |
| Pruned | 已被剪裁（正文已替换为占位符） | — |

> 与研究稿的差异：不引入 `Archived`。剪裁单调（被剪的条目不会恢复，见 §1.2 决策 A），Pruned 即终态；条目若随消息被物理删除则整条移除。

### 4.2 ResourceRef

| 字段 | 类型 | 说明 |
|---|---|---|
| `path` | String | **归一化后**的路径（去 `./` 前缀、统一分隔符；V1 不做符号链接解析） |
| `version` | Option\<String\> | 内容 hash（对读取类条目 = 读取结果内容的 hash） |
| `line_range` | Option\<(usize, usize)\> | 部分读取的行范围（来自 read 工具参数） |

### 4.3 ContextEvent（事件）

| 事件 | 来源 | 触发的索引动作 |
|---|---|---|
| `ToolCompleted { call_id, tool_name, args_summary, is_error }` | agent loop 工具完成处理点 | 新建条目；查询类计算指纹查重；读取类记录版本/行范围 |
| `FileWritten { path }` | write_file / edit_file 成功 | 该路径所有读取条目标 Stale；路径版本失效；**全局 revision +1** |
| `WorkspaceChanged` | 任何 bash 命令执行完成（激进策略） | 全局 revision +1；所有查询类条目按 revision 规则标 Stale |
| `LoopReset` | 新 agent loop 启动 | 重建/清空索引 |

> 与研究稿的差异（需确认，见第 12 节 D1）：研究稿中 `WorkspaceChanged` 同时把**文件读取条目**标 Stale。本设计 V1 收窄为：**bash 引起的 revision 递增只使查询类条目失效，文件读取条目仅在路径精确匹配的 write/edit 后失效**。理由：bash 多数是构建/测试命令，不改源码；对文件读取过度标记会导致昂贵重读。外部编辑检测（watcher）留待 V2，届时再放宽。

### 4.4 工作区 revision

- 单调递增 u64 计数器，属于 `ContextIndex`，per-loop。
- 递增规则（V1，激进策略）：

| 触发 | 递增 | 说明 |
|---|---|---|
| write_file / edit_file 成功 | +1 | 同时精确标记该路径读取条目 Stale |
| 任何 bash 命令执行完成（无论成败） | +1 | 无法归因路径，宁可激进；漏标只是少剪（安全），错标可恢复 |
| read_file / grep / glob / list / fetch | 不递增 | 只读操作 |

- 每个查询类条目创建时记录 `created_revision`；`current_revision > created_revision` 即为 Stale 候选。

### 4.5 剪裁候选与计划

| 类型 | 字段 |
|---|---|
| `PruningCandidate` | entry_id、reason（StaleResource / Superseded / Duplicate）、estimated_saved_tokens（prompt 口径）、priority |
| `PruningPlan` | 候选列表（已过滤保护规则、按 priority 排序）、total_reclaim_tokens |

优先级表（V1 子集，沿用研究稿）：

| 优先级 | 策略 | 信息丢失风险 |
|---:|---|---|
| 100 | Duplicate（完全重复的工具结果） | 极低 |
| 95 | Superseded（被完整覆盖的文件读取 / git status/diff 自我替代） | 极低 |
| 90 | Stale（文件内容过期） | 低 |
| 80 | Stale（查询类结果过期） | 中低 |

## 5. 各模块详细设计

### 5.1 ContextIndex（visp-context::index）

**数据结构**：

| 索引 | key → value | 用途 |
|---|---|---|
| 主表 | entry_id → ContextEntry | 条目状态与元数据 |
| 路径版本表 | 归一化路径 → { last_version, last_write_revision } | 文件读取失效判定 |
| 路径条目表 | 归一化路径 → Vec\<entry_id\> | write 后批量标 Stale |
| 指纹表 | fingerprint → entry_id | 重复检测 |

**并发模型**：`ContextIndex` 内部可变性由 `RwLock` 保护；以 `Arc<RwLock<ContextIndex>>` 形式被两方共享——

1. `AgentLoopContext` 持有句柄（事件侧：工具完成、write/edit、bash 完成时更新）；
2. per-loop 的 `PruningTrimmer` 持有句柄（构建侧：评估与标记 Pruned）。

事件侧只做「新建条目 + 状态标记 + revision 递增」，均为 O(路径关联条目数) 的轻量操作，不触碰消息内容。

**消息与条目的关联**：条目通过 `entry_id ↔ Message.message_id` 关联。占位符替换为**原地修改**（history 是单调可变账本，见 §5.4.1，替换与物理删除同层级），替换后同步做两件事：① 该消息的 `estimated_tokens` 更新为占位符尺寸；② 追加量计数器扣减「原正文与占位符的尺寸差」，保持占用账本 `锚点 + 计数器` 的不变量。索引中对应条目标记 Pruned；若该消息随后被 base trimmer 物理删除，索引同步移除其条目。

### 5.2 事件接入点（visp-core / agent_loop 集成）

| 集成点 | 位置 | 动作 |
|---|---|---|
| 消息 id 分配 | `commit_message`（agent_loop.rs:178） | 为每条消息分配 `message_id`（loop 内自增计数器） |
| 工具结果入索引 | `execute_tool_calls` 结果处理点（agent_loop.rs:1688-1690，此处有 tool_name 与参数） | 发 `ToolCompleted`；按工具类别建条目；查询类算指纹；读取类记版本/行范围 |
| write/edit 成功 | 同上处理点，按 tool_name 分支 | 发 `FileWritten { path }`（path 从工具参数提取） |
| bash 完成 | 同上处理点 | 发 `WorkspaceChanged` |
| 循环结束 | loop 退出 | 索引随 `AgentLoopContext` 释放 |

**Message 类型变更**（visp-core，最小改动）：

| 新增字段 | 说明 |
|---|---|
| `message_id: u64` | `commit_message` 分配；DB 自增 id 与其无关（DB 是持久层计数，loop 内计数独立） |
| `tool_name: Option<String>` | tool 结果消息补充工具名；同时修复 DB 落库时 tool 结果行 `tool_name` 列为空的问题 |

**工具参数提取**：`ToolCompleted` 事件需要 args 摘要（path、query、command 等）。工具结果处理点能拿到原始 `ToolCallRequest.arguments`（JSON 字符串），由 visp-context 提供按工具名的字段提取逻辑（只提取剪裁需要的少量字段，解析失败则该条目降级为不可剪裁的 CommandOutput——安全降级）。

### 5.3 剪裁策略（visp-context::pruning）

`PruningStrategy` trait：输入 `ContextSnapshot`（索引快照 + 当前 revision + 保护规则参数），输出 `Vec<PruningCandidate>`。引擎汇总所有策略候选、去重（同一 entry 取最高优先级）、排序、生成计划。

#### 策略 1：Duplicate（指纹去重，priority 100）

- 适用：SearchResult、DirectoryListing、CommandOutput（含 git diff/status）。
- 判定：新条目入索引时，指纹（工具名 + 规范化参数 hash + 结果内容 hash）命中已有**同 revision** 条目 → 旧条目标 `Superseded`，`superseded_by` 指向新条目。
- 规范化：参数取原始字符串 hash，V1 不做语义归一化（`rg foo` 与 `rg --json foo` 视为不同）。
- 注意：不同 revision 下相同输出**不**去重（工作区可能已变化，旧结果语义不同）。

#### 策略 2：Superseded（范围覆盖，priority 95）

两个子规则：

a) **文件读取覆盖**：同归一化路径 + 同版本 hash，且新条目行范围完整覆盖旧条目行范围 → 旧条目 `Superseded`。部分重叠（如 1–100 与 80–200）不覆盖。全文件读取（无行范围）覆盖一切同版本部分读取。

b) **git status/diff 自我替代**：同参数的新调用且 revision 更新 → 旧条目 `Superseded` 而非 Stale（新结果完整表达同语义查询的最新状态，剪掉旧的无信息损失）。grep/glob 参数不同的新调用只能标 Stale，不能替代。

#### 策略 3：Stale（revision 过期，priority 90/80）

- 文件读取（90）：条目路径的 `last_write_revision > created_revision` → Stale。
- 查询类（80）：`current_revision > created_revision` → Stale（事件侧已在 `WorkspaceChanged` 时批量标记，此处只需汇总）。
- Stale 只表示**进入候选池**，实际剪裁仍受保护规则约束。

#### 保护规则（引擎统一执行，对所有策略生效）

| 规则 | 默认值 | 说明 |
|---|---|---|
| `keep_recent_tool_calls` | 8 | 最近 8 条工具条目永不剪裁（agent 正在使用的上下文） |
| `pinned` | — | V1 恒 false，检查保留 |
| `last_accessed` | — | V1 不启用基于访问时间的策略（研究稿 priority 30），字段预留 |

#### 收益估算

`estimated_saved_tokens = for_prompt(原条目) − for_prompt(占位符)`。**必须用 prompt 可见口径**：一条 50KB 的工具结果在 prompt 中已被截到 8000 字符（约 2000 token），剪掉它只省约 2000 token 而非 12K。这保证 `min_reclaim_tokens` 判断和「剪完是否达标」的预期不失真。

### 5.4 调度与执行（PruningTrimmer，visp-context::lib）

**生命周期与装配**：`SessionManager::start_loop` 为每次 loop 构造 `PruningTrimmer::new(base: Arc<dyn ContextTrimmer>, index: Arc<RwLock<ContextIndex>>, config: PruningConfig)`，注入 `AgentLoopContext.context_trimmer`。全局共享的 base trimmer **退化为仅工具输出截断**（8000 字符，轮次丢弃逻辑随本设计废弃移除）；`ContextTrimmer` trait 签名演进为结构化入参（history + 锚点 + 计数器 + system tokens + 预算参数），由本设计承担（§5.4.2），`NoopTrimmer` 与现有测试随该演进一并迁移。

**trim 执行流程**（每次 LLM 调用前，即现有 `PromptBuilder::build` → `trimmer.trim` 路径）：

```
PruningTrimmer::trim(结构化入参: history, anchor, pending, system_tokens, max_ctx, output_reserve)
  1. 计算占用 occupied：
     锚点存在（usage 有效）→ occupied = anchor + pending（真实口径，§5.4.1 账本）
     锚点缺失 → occupied = system_tokens + Σ for_prompt(history)（整段估算回退）
  2. 预算线 budget_line = available − headroom
     （available = max_ctx − max(output_reserve, 4000)，封顶 75%；
       headroom = max(available × 10%, 2500)，口径见 §5.4.1）
  3. occupied / budget_line < trigger_ratio (0.60)？
     → 跳过剪裁，直接委托 base trimmer（仅截断）（日常路径，零 cache 破坏）
  4. 引擎评估 → 过滤保护规则 → 生成计划
  5. total_reclaim < min_reclaim_tokens (4096)？
     → 跳过剪裁（不值得破坏 prompt cache），委托 base trimmer（仅截断）
  6. 应用计划：对 history 中计划内条目对应的消息**原地**做占位符替换；
     该消息 estimated_tokens ← 占位符尺寸；pending 计数器 −= （原正文 − 占位符）尺寸差；
     索引中这些条目标记 Pruned；更新 last_accessed
  7. 替换后的 history 交给 base trimmer 做工具输出截断（8000 字符，无整轮丢弃）；
     base trimmer 物理删除的消息，索引同步移除对应条目
```

**与 base trimmer 的顺序**：先剪裁（原地替换，轮次结构不变）后截断。轮次裁剪已废弃，剪裁后若仍超预算**没有主动兜底**：由 `LlmError::ContextOverflow` 强制剪裁 + 重试一次做最后防线（§5.4.2），最终兜底由后续的上下文压缩（独立设计）承担；`target_ratio` (0.40) 在 V1 仅作为日志观测指标，不强制。

#### 5.4.1 占用账本（锚点 + 追加量计数器，并入 usage-anchored）

> 本节机制并入自已废弃的 `2026-12-01-usage-anchored-context-trim-design.md`，由本设计自包含承担。

**锚点数据结构**（agent loop 运行态，不持久化）：

- `real_prompt_tokens: Option<u32>` — 最近一次成功请求的真实 prompt 总 token
- `pending_append_tokens: i64` — **追加量计数器**：自锚点设定以来 history 的净变化量。消息入 history 时累加该消息已知尺寸，物理删除时扣减被删消息已知尺寸，锚点更新时清零

不变量：`real_prompt_tokens + pending_append_tokens` = 当前占用的最优估计 = 若现在发送将发出的总量。

**锚点口径（关键决策）**：`UsageInfo.input_tokens` 不含 cache（openai 语义），剪裁关心的是"实际发送的上下文大小"，因此锚点 = `input + cache_read + cache_creation`。三者任一缺失按 0 处理；三者全缺（provider 不上报 usage）→ 锚点为 None。**usage 有效性判定：`input + cache_read + cache_creation > 0` 才可用**——DB 实测 z-ai / deepseek 系 flash 模型约 10% 的流式 tool_call 响应返回 usage 全 0，若误当有效值会使锚点塌缩为 ~0、剪裁永不触发。usage 到达时机各 provider 不同（Anthropic 在 `message_start`/`message_delta`，OpenAI 系仅在最后一个 chunk），锚点更新统一放在**流正常结束后**，此时均已可用。

**更新时机**：

- 流正常结束且 usage 有效 → 锚点 ← R_N、pending ← 0（此刻 history 恰为上次发送集合，R 精确覆盖全部）
- usage 全 0 / 缺失 / 流中断 / 请求失败 → 锚点与计数器均保持不动（旧 R + 计数器仍是最优估计）；新增 assistant 消息尺寸退化为估算（受 output reserve 约束，有界）
- 模型切换 → 锚点置 None、计数器清零（旧模型的 token 数对新模型无意义），同时 system token 改查新模型的快照；被剪掉的消息不恢复（决策 A：DB 里有但选择不回灌，找回意义有限，窗口保持现状）

**记账同步（高危实现点）**：计数器与 history 增删必须严格同步，history 写入收敛为前置设计（`2026-12-06-history-commit-entry-refactor-design.md`）的两个入口，记账挂在其上，禁止旁路直接 push：

- `commit_message()`：12 处业务消息的统一提交入口（落库先行 → 成功后记账 + push）
- `push_ephemeral()`：2 处临时 steering 消息的入口（记账 + push，不落库）
- `cleanup_orphan_tool_uses` 删除点同批挂账

**前置迁移（✅ 已完成，2026-12-06 计划步骤 2-4，收尾于 commit `ae456e6`）**：入口收敛已全部落地——`push_ephemeral`（agent_loop.rs:211）已移除 `#[allow(dead_code)]`，原 3 处旁路全部迁入两入口：

| 旁路点 | 原位置（迁移前） | 内容 | 迁移结果 |
|---|---|---|---|
| doom-loop 警告 | agent_loop.rs:1279 | system 提示消息 | 已改走 `push_ephemeral`（现 :1277） |
| 截断续传通知 | agent_loop.rs:2202 | system 提示消息（`TRUNCATION_CONTINUE_NOTICE`） | 已改走 `push_ephemeral`（现 :2208） |
| partial assistant 保存 | agent_loop.rs:2032 | 流中断时的真实 assistant 消息（直接 push + 手动 `sm.append_message`） | 已改走 `commit_message`（现 :2033，语境 `"partial assistant message"`），落库失败语义收敛为 Error 事件 + 会话终止 |

旁路消息若不迁移，记账会漏记 → 占用低估 → 剪裁过晚；其中 partial assistant 是真实尺寸最大的漏记源，必须迁移。迁移本身属于前置重构的收尾，不引入新行为。

漏记追加会使占用低估 → 剪裁过晚 → 超窗；多扣删除同样低估。

**新增消息尺寸来源**：

| 新增消息 | 尺寸来源 |
|---|---|
| assistant 回复 | **真实 output_tokens**（同一次 UsageInfo，流结束时已完整，同时回写 estimated_tokens） |
| tool 结果 | 估算，被 8000 字符截断封顶（≤2000 token） |
| 新 user 消息 | 估算（bytes/4），入 history 时记账 |

`estimated_tokens` 字段语义由此升级为"该消息的已知最优尺寸"：assistant 消息是真实值，tool / user 消息是估算值，trimmer 与记账均使用该字段。`output_tokens` 可能包含未入库的隐藏推理 token（o 系 reasoning），以其为 assistant 尺寸会偏大——安全方向（宁多剪），且每次请求自校准，不处理。

**注意：锚点存在时 occupied 不再单独加 system_tokens**——R_N 已含 system，实现时若再加一遍会双重计数；system token 参数仅用于锚点缺失的估算回退路径。

**会话恢复（restart / resume）**：不持久化锚点，也不从 DB 重算——锚点与计数器是运行态账本，DB 里是全量历史。恢复时锚点置 None、计数器清零，加载完整历史走整段估算（现状行为），首次请求后自校准。代价仅重启后第一次检查用估算，一轮即消失。

#### 5.4.2 发送前检查时机与 ContextOverflow 最后防线

**检查时机**：剪裁检查与动作的唯一触发点是**即将构建/发送请求前**（现有 `PromptBuilder::build` → trimmer.trim 路径）：

- LLM 回复到达后**不检查、不剪裁**：回复只做两件事——入 history（计数器累加真实 output_tokens）、回写 estimated_tokens。回复后用户可能不再发起新请求，检查懒触发地挂在"即将发送"上，会话空闲期零剪裁动作
- **tool 循环内每次请求前都检查**：一轮多工具调用时，每次构建请求前都过一遍检查，轮内累积的工具结果不会漏检
- 检查即发送总量：occupied = 锚点 + 计数器，已包含自上次发送以来的全部新增，无需单独的"待追加"项

**ContextTrimmer trait 演进**：`trim` 入参从散参数演进为结构化输入，包含：history（已过滤 skip_context）、锚点（真实 prompt tokens，可缺省）、追加量计数器当前值、max_context_tokens 与 output 预留（沿用现有启发式 `max(output_tokens, 4000)`，封顶 75%）、system token 数（真实值或估算值，trimmer 不关心来源）。

**system prompt token 来源（优先级）**：① 真实值——prompt 快照表 `tokens` 列（探测所得，按 provider/model/cwd 键），daemon 侧构建 agent loop 配置时查快照并注入；② 回退——现有 system 消息本地估算（快照不存在 / 探测失败 / 模型刚切换还没建快照）。快照 tokens 含探测问题本身的几个 token 开销，忽略（误差 <0.1%）。

**ContextOverflow 错误驱动兜底（最后防线）**：provider 返回 context length 超限错误时，强制剪裁到最小安全集并自动重试一次。识别方式：`visp-llm` 新增 `LlmError::ContextOverflow` 变体与 `classify_api_error` 共享判定（模式匹配各家超限文案：Anthropic `prompt is too long` / OpenAI 系 `maximum context length`、`context_length_exceeded` 等，宽松兜底 `context length` / `too many tokens`），三个 provider 的 `Api` 错误出口统一走它；agent_loop 只匹配变体，不做字符串匹配。误判代价仅多剪一次重试，漏判代价是用户直接见报错，故匹配放宽。该兜底覆盖检查点之外的残余场景（计数器同步缺陷、provider 口径差异、估算严重低估），不引入新估算；重试成功后锚点以真实 usage 立即重建、计数器清零，仍失败则按现有 `LlmApi` 上报。

**占位符替换规则**（保持供应商消息校验通过）：

- 只替换 tool 结果消息的 `content`；`role`、`tool_call_id`、消息条数、顺序全部保留 → OpenAI/Anthropic 的 tool 配对校验不受影响。
- 占位符文案按 reason 区分，并携带恢复线索：

| reason | 占位符示例 |
|---|---|
| 文件版本过期 | `[Pruned: stale file content. Path: src/main.rs. Re-read if needed.]` |
| 被覆盖 | `[Pruned: superseded by a later read of src/main.rs.]` |
| 重复 | `[Pruned: duplicate result of an identical earlier query.]` |
| 查询过期 | `[Pruned: stale query result (workspace changed). Re-run if needed.]` |

- 替换后原地更新该消息的 `estimated_tokens` 为占位符尺寸，并同步扣减追加量计数器（原正文与占位符的尺寸差），保证后续占用账本准确。
- assistant 消息的 `tool_calls` **不动**（配对另一半必须存在）。

**prompt cache 影响声明**：步骤 6 修改了历史中较早消息的内容，会使该位置之后的缓存失效。这是设计接受的代价，由三重条件（60% 阈值 + 4096 最小回收 + 保护规则）保证每次破坏缓存都值回票价。

### 5.5 会话恢复与索引重建

- 索引为**内存态，不持久化**。会话恢复（`start_loop` 从 `SessionStore` 读回 history）时重建索引：
  - 遍历历史，为每条 tool 结果消息重建条目；
  - 版本 hash 从存储的结果内容重新计算；行范围/路径/参数从对应 assistant 消息的 `tool_calls[].arguments` 反解；
  - revision 重建：无法恢复历史 revision 序列，重建时所有条目 `created_revision = 0`、`current_revision = 0` → 恢复后首轮不标记 Stale（保守，漏标只是少剪）。
- 重建失败的条目（参数反解失败）降级为不可剪裁，不影响其余条目。
- Pruned 状态不持久化：重启后条目回到 Active，若仍失效会在下次达到阈值时再次被剪——自愈，无需处理。

### 5.6 配置（visp-config）

`daemon.toml` 新增节（visp-config 为真源，`docs/daemon.example.toml` 同步更新）：

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `pruning.enabled` | true | false 时 start_loop 直接注入 base trimmer（零开销路径） |
| `pruning.trigger_ratio` | 0.60 | 触发阈值 |
| `pruning.target_ratio` | 0.40 | 观测指标（V1 不强制） |
| `pruning.min_reclaim_tokens` | 4096 | 最小回收量 |
| `pruning.keep_recent_tool_calls` | 8 | 最近 N 条工具条目保护 |
| `pruning.strategies.duplicate / superseded / stale_resource` | true / true / true | 策略开关 |

不新增 proto 字段：剪裁完全在 daemon 侧，TUI/ACP 无感知。

## 6. 依赖关系

```
visp-core ──► visp-context ──► visp-daemon（装配）
   ▲                                │
   └────── visp-config ◄────────────┘（PruningConfig 读取）
```

- visp-context 依赖 visp-core（Message/ContextTrimmer trait），新增依赖 visp-config（读取 PruningConfig）或由 daemon 传参解耦——**采用后者**：visp-context 定义自己的 PruningParams，daemon 负责从 visp-config 转换，避免 context → config 依赖。
- visp-tools / visp-proto / TUI / ACP：无改动。
- visp-core：`LlmError` 新增 `ContextOverflow` 变体（`error.rs:27`，agent_loop 在同 crate 内匹配变体）；visp-llm 仅新增 `classify_api_error` 共享判定（§5.4.2），不改请求/流式接口。

## 7. 核心数据流

```
工具执行完成 (agent_loop)
  │
  ├─ commit_message / push_ephemeral: 消息入 ctx.history（统一入口，同步记账，§5.4.1）
  │
  ├─ 索引更新（立即，只改元数据）
  │    ├─ ToolCompleted → 建条目 / 指纹查重（可能标 Superseded）
  │    ├─ write/edit 成功 → FileWritten: 路径读取条目标 Stale，revision+1
  │    └─ bash 完成 → WorkspaceChanged: revision+1，查询条目标 Stale
  │
  ▼
下一次 LLM 调用前 (PromptBuilder::build → PruningTrimmer::trim)
  │
  ├─ 占用 < 60%？ ──是──► 委托 base trimmer（仅截断，无剪裁）
  │
  ├─ 评估策略 → 候选（过滤保护规则）→ 回收量 < 4096？ ──是──► 委托 base trimmer（仅截断）
  │
  ├─ 应用计划：原地替换占位符，estimated_tokens 与 pending 计数器同步扣减，索引标 Pruned
  │
  ├─ base trimmer：工具输出截断（8000 字符，无整轮丢弃）；物理删除的消息同步移除索引条目
  │
  ▼
[system] + 处理后消息 → LLM
  │
  └─ 流正常结束（usage 有效）→ 锚点 ← R_N、pending ← 0；assistant estimated_tokens ← 真实 output_tokens（§5.4.1）
```

## 8. 分期实施

### V1（本设计范围）

| 能力 | 对应研究稿条目 |
|---|---|
| Tool Result Clearing（占位符替换 + 配对保留） | §3 |
| Duplicate Detection（指纹去重） | §2.3 |
| Resource Version Tracking（revision + 路径版本，工具驱动） | §2.1（不含外部编辑检测） |
| File Read Coverage（同版本范围覆盖） | §2.2 |
| git status/diff 自我替代 + 查询类 revision 过期 | §2.3.5（revision 级） |

### V2（后续评估，本设计只预留接口）

| 能力 | 预留点 |
|---|---|
| 外部编辑检测（文件 watcher / mtime 抽查） | `FileChanged` 事件类型已定义，接入即生效 |
| 路径级精细失效（grep 命中文件交集） | ResourceRef 已含路径，策略可细化 |
| 结构化测试输出 + 历史测试结果剪裁 | 新策略实现 PruningStrategy 即插入 |
| 已完成阶段剪裁 / 语义相关性 / LLM 评分 | 策略开关已预留 |
| 压缩（compaction） | 独立设计，剪裁后仍超预算时触发 |
| restore_context 工具 | V1 以「重跑工具」替代，占位符已含提示 |

## 9. 边界情况

| 情况 | 处理 |
|---|---|
| 剪后仍超预算 | **无主动兜底**（轮次裁剪已废弃）：由 `LlmError::ContextOverflow` 强制剪裁 + 重试一次做最后防线（§5.4.2）；最终兜底由后续的上下文压缩（独立设计）承担 |
| usage 全 0 / 缺失（z-ai / deepseek 系约 10%） | 锚点不可用 → 占用回退整段估算（§5.4.1），剪裁 trigger 判断照常进行，行为与现状一致 |
| 估算回退期的占用误差 | 低估 → 剪裁过晚 → `LlmError::ContextOverflow` 强制剪裁 + 重试兜底（§5.4.2）；高估 → 过早剪裁破坏 prompt cache（安全方向，宁多剪）。此为常态路径而非极端路径：无候选可剪且占用已超预算时请求原样发出，由 ContextOverflow 承接 |
| 锚点缺失（新会话 / 刚切换模型 / 刚恢复） | 占用整段估算回退；首次成功请求后锚点自校准，剪裁判断自动切换到真实口径 |
| 模型切换 | 锚点清零、计数器清零（§5.4.1）；索引保留但条目状态不因切换改变，占用回退估算一轮 |
| 剪裁后消息被 base trimmer 物理删除 | 索引同步移除对应条目（Pruned 条目随消息删除，无悬挂引用） |
| 空历史 / 无工具条目 | 索引为空，评估返回空计划，走 base trimmer（仅截断） |
| 工具参数 JSON 解析失败 | 条目降级为不可剪裁的 CommandOutput（无 ResourceRef、无指纹），只参与 revision 过期 |
| 剪裁候选全部被保护规则过滤 | total_reclaim = 0 < 4096，跳过剪裁 |
| 同一 entry 被多个策略命中 | 取最高 priority，reason 取该策略 |
| 孤儿 tool 消息（无配对 assistant） | 由 agent_loop 现有 `cleanup_orphan_tool_uses` 处理（agent.rs:698 起），与 trimmer 无关；剪裁层只替换 content 不动结构 |
| 子 agent loop | 每个 loop 独立索引与 trimmer 实例，互不干扰；子 agent 同样受益 |
| pruning.enabled = false | 不创建索引，不更新事件；base trimmer 仅做工具输出截断（轮次丢弃已随本设计废弃） |
| 会话恢复 | §5.5 重建流程，保守初始化 |
| 截断与剪裁叠加 | 剪裁决策用 for_prompt 口径（已含 8000 字符截断影响）；工具层 100KB 截断发生在入历史前，索引记录的是截断后内容，hash 一致性成立 |

## 10. 不做什么

- 不实现压缩（compaction）/ LLM 摘要 —— 独立设计
- 不实现外部文件 watcher（V1 revision 全部由工具行为驱动）
- 不实现 restore_context 工具（以重跑工具替代）
- 不实现 pinned 机制（字段预留，无入口）
- 不做路径级精细失效（grep 文件交集）、结构化测试输出、阶段剪裁、语义剪裁（V2）
- 不修改 proto / TUI / ACP
- 不持久化索引或 Pruned 状态
- 不自行演进 `ContextTrimmer` trait 签名之外的新机制（结构化入参演进由本设计承担，见 §5.4.2）；**废弃 base trimmer 的三段式轮次丢弃**（HEAD/MIDDLE/TAIL、drop_old_turns、keep_head_and_tail），base trimmer 退化为仅工具输出截断
- 不实现上下文压缩（compaction）——它是轮次裁剪废弃后的最终兜底，作为后续独立设计
- 不做参数语义归一化（别名、引号差异视为不同查询）

## 11. 验收标准

1. 单元测试（visp-context）：
   - 指纹去重：同 revision 同参数同输出 → 旧条目 Superseded；不同 revision → 不去重
   - 范围覆盖：1–300 覆盖 1–100/1–200；部分重叠不覆盖；跨版本不覆盖
   - revision 过期：write/edit 后路径读取条目 Stale；bash 后查询条目 Stale、读取条目不标
   - 保护规则：最近 8 条工具条目不被剪
   - 调度：占用 < 60% 不剪；回收 < 4096 不剪；达标时正确替换占位符且 tool_call_id/role/条数不变
   - 占用口径：锚点存在时 occupied = anchor + pending（§5.4.1 账本）；锚点缺失回退整段估算；usage 全 0 时回退估算路径
   - 记账同步：剪裁后消息 estimated_tokens ← 占位符尺寸、pending 扣减尺寸差；base trimmer 物理删除消息后索引条目同步移除
   - 收益口径：大结果条目的 estimated_saved_tokens 按 8000 字符截断后计算
2. 集成场景测试：read → edit → re-read 序列中，V1 读取被剪为占位符，V2 保留，配对完整
3. 会话恢复后索引重建，恢复后首轮不误标 Stale
4. `pruning.enabled = false` 时仅保留工具输出截断（轮次丢弃已废弃，与现状不一致是预期行为）
5. 全量 `cargo test --workspace`、`cargo clippy --workspace -- -D warnings`、`cargo fmt -- --check` 通过
6. 现有 visp-context / visp-core 测试随本设计的 trait 签名演进一并适配后通过；三段式轮次裁剪相关测试（drop_old_turns / HEAD / TAIL / keep_head_and_tail）随废弃一并移除，不迁移

## 12. 待确认决策点

| # | 决策 | 本设计倾向 | 备选 |
|---|---|---|---|
| D1 | bash 是否使文件读取条目失效 | 否（只失效查询类，避免昂贵重读） | 研究稿原案：全部失效（更激进，靠重读恢复） |
| D2 | 索引是否持久化到 DB | 否，内存 + 重建 | 持久化 Pruned 状态（收益低） |
| D3 | target_ratio 是否强制 | 否，V1 仅观测 | 强制（需引入细粒度回收，复杂度高） |
| D4 | `Message` 新增字段方案 | `message_id` + `tool_name` 两个 Option/默认字段 | 不改 Message，索引用位置对齐（脆弱，恢复后错位） |
