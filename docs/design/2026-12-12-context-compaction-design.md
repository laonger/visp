# Visp 上下文压缩（Context Compaction）详细设计

> 依据：`docs/learn/context-management.md`（OpenCode 压缩机制研究稿）、`docs/learn/coding-agent-context-compaction.md`
> 前置：`docs/design/2026-12-10-context-pruning-design.md`（剪裁层，已实现）——该设计明确将 LLM 摘要压缩留给独立设计，并以本设计为其最终兜底。
>
> 行号锚定：本文引用行号锚定于当前 HEAD（2026-12-12），后续变更以符号名为准。

## 1. 目标

为 visp 增加**基于 LLM 摘要的上下文压缩（compaction）**：当会话历史接近模型窗口预算时，把较早的消息折叠为一份结构化摘要（checkpoint），此后的 prompt 只发送「摘要 + 一段近期原文」，从而在对窗口无上限增长的会话中保持可持续工作，且**不丢失原始消息**。

一句话：**历史折叠为可持久化的 checkpoint，prompt 组装取「最新 checkpoint + 尾部原文」，原始消息在内存与 DB 中均不改写。**

### 1.1 与现有上下文管理机制的关系

| 机制 | 作用 | 与压缩的关系 |
|---|---|---|
| 工具输出截断（visp-tools 100KB / visp-context 8000 字符） | 单条输出尺寸上限 | 正交，先于一切 |
| 剪裁层（stale/duplicate/query_stale → 占位符） | 回收可重建的工具输出 | **先剪裁**（廉价、无损），剪裁后仍超阈值才压缩 |
| 预算账本（真实 usage 锚点 + pending 追加量） | 占用测量 | 压缩触发判断复用该口径 |
| `ContextOverflow` 兜底（清空工具输出 + 重试一次） | API 报错后的最后防线 | 压缩降低其触发概率；压缩失败时仍由其兜底 |
| prompt 快照（`prompt_snapshot` 表） | 按 `(provider, model, cwd)` 记录 system+tools 的真实 token | **压缩预算的 system_tokens 真值来源** |

**分工原则：剪裁回收「可重建的冗余」，压缩回收「已过时的过程历史」。**

### 1.2 设计原则

1. **非破坏性**：原始消息不改写、不删除。压缩只新增 checkpoint 记录，prompt 组装时裁剪视图。DB 仍是历史真源，TUI 回放行为不变。
2. **回合边界切割**：切割点只能落在完整回合之间，绝不拆分 assistant(tool_calls) 与其 tool 结果的配对（tool_call 配对完整性是硬约束）。
3. **checkpoint 模型而非就地改写**：参考研究稿的 checkpoint 方案——记录 `(session, up_to_index, summary)`，组装时取最新 checkpoint + 其后消息，天然支持 resume、重复压缩链、审计。
4. **确定性外围 + LLM 内核**：切割点选择、摘要输入组装、预算计算全部是确定性逻辑（可单测）；只有「生成摘要正文」这一步依赖 LLM。
5. **失败不损失状态**：压缩任何一步失败（LLM 超时、输出不合格、DB 写失败）都视为本次压缩未发生，会话照常继续。

## 2. 模块划分

```
visp-context     （新增 compaction 子模块，纯逻辑）
                 切割点选择、摘要输入序列化、摘要 prompt 组装、checkpoint 感知的历史视图
visp-core        （小改）PromptBuilder 接入历史视图与 system_tokens 覆盖；
                         agent 主循环入口（追加本回合 user 消息之前）执行自动压缩；
                         SessionStore trait 扩展 checkpoint 读写（提供默认实现）；账本重置
visp-db          （新增）schema v8：session_checkpoint 表 + CheckpointRepo（覆写 trait 方法）
visp-config      （小改）CompactionConfig 定义（含校验规则）
visp-command     （小改）新增 /compact 命令解析
visp-tui         （小改）/compact 帮助与补全（结果以 transient 状态行展示，不入历史）
visp-daemon      （中改）手动压缩拦截与执行（复用 core 压缩例程）；压缩期会话互斥标志；
                         命令终态帧；启动/切模型时提供 system_tokens 真值
```

不新增 crate。理由：压缩逻辑量级小于现有剪裁层，且与 `PromptBuilder`/agent loop 耦合紧密，拆 crate 收益不足。

### 2.1 各模块职责

| 模块 | 职责 |
|---|---|
| `visp-context::compaction` | ① 依据预算与轮次策略选择切割点（回合边界、最小保留尾部）；② 把待压缩消息序列化为摘要输入（工具输出按上限裁剪）；③ 生成摘要 prompt；④ 构造「摘要伪消息 + 尾部原文」的 effective history；⑤ 预算判定（是否触发、目标占用是否达成） |
| `visp-core`（agent loop） | 在 agent 主循环入口、**追加本回合 user 消息之前**判定并执行自动压缩（此时 history 仅为上一回合终态，序号与 DB 行序一致）；调用 provider 生成摘要；写 checkpoint（经 SessionStore）；成功后重置账本锚点 |
| `visp-core`（PromptBuilder） | 接受 effective history（已折叠视图）替代全量 history；接受 `system_tokens_override` 注入快照真值；压缩后条目不再参与剪裁索引 |
| `visp-db` | checkpoint 持久化与查询：latest by session、insert、列表（调试/审计） |
| `visp-daemon` | 手动 `/compact` 拦截→调用压缩例程（忙守卫先于解析）；执行期置会话内部 `compacting` 标志；回终态帧（附一行 transient 状态）/错误帧；resume 时提供 checkpoint 与 system_tokens |
| `visp-config` | `[compaction]` 配置段加载/默认值/校验 |

## 3. 核心数据设计

### 3.1 Checkpoint 记录（持久化）

| 字段 | 说明 |
|---|---|
| `id` | 自增主键 |
| `session_id` | 所属会话 |
| `prev_checkpoint_id` | 上一个 checkpoint（构成链，审计用；组装只取最新） |
| `up_to_index` | 覆盖边界：`history[0..up_to_index)` 已被摘要涵盖（0-based，半开区间） |
| `boundary_role` | 边界前最后一条消息（`history[up_to_index-1]`）的角色，校验用 |
| `boundary_hash` | 该消息的指纹：SHA-256(role + content + tool_call ids)，校验用 |
| `boundary_tool_call_ids` | 若边界消息为 assistant，其 tool_call id 列表（JSON；防空 content 碰撞），校验用 |
| `anchor_count` | 写入时 history 总条数（诊断用） |
| `message_count` | 本段覆盖的消息条数（+ 前序 checkpoint 累计，仅展示用） |
| `summary` | 摘要正文（Markdown 结构化） |
| `summary_tokens` | 摘要正文 token 数（估算或 usage 回填） |
| `input_tokens` / `output_tokens` | 本次压缩 LLM 调用的真实 usage（可空） |
| `provider` / `model` | 生成摘要时使用的模型（审计用，不参与组装） |
| `template_version` | 生成摘要所用模板标识（内置版本号，或覆盖文件内容哈希前 8 位；审计用） |
| `trigger` | `auto` / `manual` |
| `created_at` | Unix ms |

唯一约束：`(session_id, up_to_index)`。写入一律走 **UPSERT**（`ON CONFLICT(session_id, up_to_index) DO UPDATE`）：同一边界重算时覆盖旧摘要与指纹，`prev_checkpoint_id` 重新指向当前最新记录，避免「校验失败→重算」路径撞唯一约束。

**主键产生方式**：`id` 为 DB 自增主键（`INTEGER PRIMARY KEY AUTOINCREMENT`），与 `message`、`prompt_snapshot` 表同规约；INSERT 时由 SQLite 生成，内存无临时 id，写入后回填。`prev_checkpoint_id` 引用上一条记录的 `id`，仅用于审计与链式校验；prompt 组装只查「该会话最新一条」。

**锚点语义说明**：`up_to_index` 是"内存 history 中的位置序号"，**不是** DB 行 id，也**不是** `Message.message_id`。三条依据：

1. `message_id` 是运行时编号、不落库，resume 时按顺序重编为 1..N（`agent.rs` `seed_message_ids`），不可作持久锚点；DB 行 id 在加载时被丢弃（`message_repo.rs`）。
2. history 按 DB 行 id 升序加载（`message_repo.rs:103` `ORDER BY id ASC`），内存顺序 ≡ DB 行序。
3. history 只追加、不删除、不重排：新增仅 `push`；`cleanup_orphan_tool_uses`（`agent.rs:762`）为**原地改写**——orphan `tool_calls` 置 `None`、ID 错配的 tool 结果置 `skip_context = true`，**从不 `remove`**，因此序号稳定；剪裁与兜底裁剪均在副本上进行，不改变原 history。

> 第 2、3 条是整个锚点设计的地基，W4 必须以测试钉死：① `message_repo` 加载顺序断言（顺序 = DB 行 id）；② `cleanup_orphan_tool_uses` 调用前后 `history.len()` 不变、序号不变。

**锚点成立的前提（硬约束）**：ephemeral steering 消息（doom-loop 警告、截断续传提示）不写 DB、仅存在于单回合的 `AgentLoopContext` 中，下一回合重建 ctx 时自然消失。因此**只有回合起点**（`start_loop` 从 store 重建 history **之后**，且**本回合 user 消息尚未 push** 时）history 序号与 DB 行序一一对应。注意 `start_loop` 是同步函数（`session.rs:350`），只负责重建 ctx 与置状态，无法执行 async 摘要调用；压缩的实际执行点是 **agent 主循环入口、追加本回合 user 消息之前**（`agent_loop.rs` 中 `cleanup_orphan_tool_uses` 与 append user message 之前），此时 provider、`CancellationToken` 均在作用域内。这也是 §4.1 与 O2 选择回合起点执行的原因之一。

**锚点校验（O1 决策：B + UPSERT）**

- 写入时：对 `history[up_to_index-1]` 计算 `boundary_role` / `boundary_hash` / `boundary_tool_call_ids`。哈希复用 prompt 快照现有的摘要实现（同一算法与编码），输入为 `role + "\n" + content`，assistant 消息再追加排序后的 tool_call id。
- 组装前校验（每次折叠视图构建时执行，O(1)）：`0 < up_to_index <= history.len()` 且 `history[up_to_index-1]` 的 role、重算哈希、tool_call id 集合三者全部相符。
- 任一不符 → **视为不存在 checkpoint**：回退全量历史组装，warning 日志（含 session_id、checkpoint id、期望/实际指纹），并清空剪裁账本锚点，防止后续 iteration 沿用失效边界；下一回合重新触发压缩时以同一 `up_to_index` UPSERT 覆盖。
- `anchor_count` 仅用于诊断输出，不参与判定（同位置消息被替换时只有指纹能发现）。

### 3.2 配置项（`[compaction]`）

| 配置 | 默认 | 说明 |
|---|---|---|
| `enabled` | true | 总开关（关闭后 `/compact` 也不可用） |
| `trigger_ratio` | 0.75 | 占用率超过 `available × trigger_ratio` 触发自动压缩 |
| `target_ratio` | 0.30 | 压缩后期望占用率上限，基准为 `available × target_ratio`（与触发线同基准） |
| `keep_recent_turns` | 3 | 至少保留最近 N 个完整回合原文（最少保留量，不是压缩终止条件） |
| `min_messages` | 6（**未实现**） | 少于该条数不做自动压缩（避免小会话反复触发）；当前改由「触发阈值 + 切割点返回 `None`（无可压缩量）」间接规避 |
| `max_summary_tokens` | 2000 | 摘要正文上限；超限视为输出不合格 |
| `summary_provider` | 空（跟随会话 provider） | 摘要模型 provider；显式填写才覆盖 |
| `summary_model` | 空（跟随会话 model） | 摘要模型；显式填写才覆盖（如换更便宜的模型） |
| `timeout_secs` | 60 | 摘要 LLM 调用超时 |
| `failure_cooldown_turns` | 3 | 连续失败后跳过的回合数（退避） |
| `max_consecutive_compactions` | 3 | 连续自动压缩次数上限，达上限强制退避一个 `failure_cooldown_turns` 周期（防「压缩→仍越线→再压缩」烧钱循环）；`0` = 不限制，手动 `/compact` 不计入 |
| `summary_max_context_tokens` | 0（跟随会话模型） | 摘要模型的上下文窗口；`summary_model` 指向另一模型时必须显式配置，用于计算摘要输入上限；为 0 且显式指定了 `summary_model` 时回退为跟随会话模型窗口并 warning |

配置加载校验（实现现状）：仅 `0 < target_ratio < trigger_ratio ≤ 1` 为硬校验，违反则拒绝启动；`summary_model` 有值而 `summary_max_context_tokens == 0` 记 warning 并回退跟随会话窗口；其余字段暂不做范围校验。

预算公式沿用剪裁层口径：

```
available = max_context_tokens − max_output_tokens − system_tokens
occupied  = 锚点(真实 usage) + pending(追加量)；无锚点时 = 全量估算
触发条件  = occupied > available × trigger_ratio
压缩目标  = occupied' ≤ available × target_ratio
           （设计稿原含「历史条数 ≥ min_messages」门槛，当前实现未落该字段）
```

其中 `system_tokens` 优先取 `prompt_snapshot.tokens`（按 `(provider, model, cwd)` 的真实值），缺失时回退估算。

**触发口径与剪裁层同源**：上式不新建第三份公式，`available` 与 `projected` 直接复用剪裁层 `compute_deficit`（`visp-context/src/engine.rs:57`，`safety_margin = 0`）的返回值。差异只在阈值：剪裁在 `projected > available` 时动作，压缩在 `projected > available × trigger_ratio` 时动作，天然满足「先剪裁、后压缩」。

**配置校验（实现现状：仅 ratio 三元组是硬错误，其余字段不校验）**：

| 规则 | 违反时行为 | 实现 |
|---|---|---|
| `0 < target_ratio < trigger_ratio <= 1` | 拒绝启动（配置错误） | ✅ `validate_compaction_section` |
| `summary_model` 有值且 `summary_max_context_tokens == 0` | warning + 回退跟随会话窗口 | ✅ 同上 |
| `keep_recent_turns >= 1` / `max_summary_tokens >= 256` / `timeout_secs > 0` / `failure_cooldown_turns <= 100` | 已实现：越界回退默认值 + warning | ✅ `normalize_compaction_section` |

**target 基准（已统一）**：`select_cut_point` 的目标线取 `available × target_ratio`，与触发线 `available × trigger_ratio` 同基准（`available` 已扣 output/system token）。这样压缩后的占用必然低于触发线，不会出现「压完仍越线 → 下一回合立刻再压」的重复摘要调用。`available == 0`（异常配置：output + system 吃掉整个窗口）时退回窗口基准 `max_context_tokens × target_ratio`，避免 target=0 导致切到最前面。

**手动路径同源**：手动 `/compact` 同样按 `(provider, model, cwd)` 读 `prompt_snapshot.tokens` 作为 `system_tokens`，使目标基准与自动路径一致；查询失败（且非 sqlite 驱动恒为 0）时回退 0，目标偏大。

**连续自动压缩上限（已实现）**：`CompactionGuard` 按会话累计连续自动压缩成功次数，达到 `max_consecutive_compactions` 时用本次回合号置入一个 `failure_cooldown_turns` 长度的冷却并把计数清零；未越触发线的回合（`BelowTrigger`）同样把计数清零。手动 `/compact` 走 `record_success`，不计入该上限。

**system_tokens 真值注入接口（实现契约）**：`TrimContext.system_tokens` 目前是 `PromptBuilder::build_with_ledger` 内部估算值（`prompt.rs:129`），调用方无法覆盖。本设计新增：

- `AgentLoopContext.system_tokens_override: Option<u32>`（`session.rs`）；
- `build_with_ledger(..., system_tokens_override: Option<u32>)`：非空时替代估算值写入 `TrimContext.system_tokens`；
- 填充时机：`start_loop` 按 `(provider, model, cwd)` 查 `prompt_snapshot.tokens` 注入；会话内切换模型时重建 ctx 再注入。

**近似声明（可接受）**：快照探针使用固定 `SNAPSHOT_DATE`、空 history、主 agent 装配（`prompt_snapshot.rs`），与会话真实 system（真实日期、`tool_guide`、自定义 `system_prompt_template`）存在偏差，方向通常为**低估**（探针更小）→ 压缩触发偏保守。这是保留估算回退、不做逐会话重探针的理由。

### 3.3 摘要结构（输出规范）

摘要按固定小节输出，缺项允许写"无"，保证不同模型输出可比、可复用：

1. 任务目标与用户需求（含原始请求要点）
2. 约束与偏好（规则、风格、禁做项）
3. 已完成工作与结论
4. 进行中工作（当前文件/函数/未完成部分）
5. 关键决策与理由
6. 代码事实（涉及路径、符号、行为约定）
7. 错误与修复记录
8. 下一步计划

摘要正文以「对话摘要（截至某时点）」的伪消息形式参与后续 prompt 组装。

## 4. 触发与执行流程

### 4.1 自动压缩（回合起点执行 + iteration 级观测）

```
用户输入
 → 回合起点（start_loop 建立 AgentLoopContext）
      · migrate history 从 store 重建（序号 ≡ DB 行序）
      · 查 prompt_snapshot 得 system_tokens 真值 → 注入 ctx.system_tokens_override
      · 加载最新 checkpoint（若 DB 有）
 → agent 主循环入口（追加本回合 user 消息之前）
        → 回合起点判定：occupied 是否超 trigger？
            否 → 正常进入 iteration 循环（剪裁层照常工作）
            是 → 执行压缩例程：
                 1. 选择切割点（回合边界，保留 keep_recent_turns）
                 2. 序列化待压缩消息（上一摘要 + [prev_cut, cut) 消息，工具输出按上限裁剪）
                 3. 调 provider 生成摘要（非流式；超时/失败/取消 → 放弃本次，进入退避）
                 4. 校验摘要（非空、token 不超 max_summary_tokens）
                 5. 写 checkpoint（DB）→ 更新内存视图 → 重置账本锚点
                 （自动压缩无任何前端提示，仅日志）
        → 进入 iteration 循环
             每 iteration 前：只算预算并 debug 记账（不压缩）
```

> `start_loop` 为同步函数（`session.rs:350`），只重建 ctx；真正的压缩发生在 `agent_loop.rs` 主循环入口——此时 history 仍是「上一回合终态」，尚未 push 本回合 user 消息，满足 §3.1 的锚点前提。

**摘要调用的实现契约**：复用 agent loop 已注入的 `LlmProvider`（`provider.rs:78`）发起一次**非流式**请求（`stream = false`；若实现仅有流式接口则收集到结束帧），请求体仅含摘要 system + user 两段、不带 `tools`。超时由 `timeout_secs` 控制；取消复用本会话 `CancellationToken`，取消即视为本次失败并立即返回、不写 checkpoint。摘要请求 usage 回填 checkpoint 的 `input_tokens` / `output_tokens`。

选择「回合起点」而非每 iteration 检查的理由：

1. **锚点正确性**：回合内 history 含未持久化的 ephemeral 消息（doom-loop 警告、续传提示），此时取的位置序号在 resume 后与 DB 边界错位（详见 §3.1）。
2. **状态机安全**：在 LLM 调用前执行压缩，会与进行中的 `assistant(tool_calls)` / tool 结果回填状态交织，且成功后必须重置账本锚点与剪裁索引。
3. **收益有限**：回合内增量几乎全是工具输出，已由单条截断 + 剪裁层 + `ContextOverflow`（清空工具输出重试）兜底；后者对本回合的效果等价于「压缩当前回合」，压缩历史前缀并不能消解本回合正在产生的增量。
4. **成本**：需在 provider 调用链内插入第二次计费/超时/取消调用。

**O7 决策：A + B。** 执行点固定在回合起点（A）；iteration 层额外做一次预算判定并 debug 记账（B），仅观测、不改行为。

**O2 结论（与 O7 一致）**：V1 不做回合内执行。日志字段：`session_id / occupied / available / ratio / over_trigger`。攒够数据后再评估「压缩到本回合起点之前」的收敛版回合内压缩（该变体锚点语义与现设计一致，本回合消息永不进摘要）。

### 4.2 手动压缩（`/compact`）

- `visp-command` 新增 `Compact` 变体，TUI 走 pending 标志 → 通过 daemon 侧拦截执行（与 `/init*` 同模式，而非纯前端命令）。
- daemon 收到后：会话必须空闲；执行与自动压缩相同的例程（trigger 判定跳过，直接按 `target_ratio` 选切割点）。
- **忙碌即拒绝（O3 决策：A）**：`Compact` 的解析/分发点放在现有受理守卫（`service.rs` 的 `decide_user_input` / `has_inflight_loop`）之后，与 `/init` 同位置，因此忙碌时直接回 `SessionBusy`，无需新增排队状态。TUI 侧本就以 `generating()` 门禁吞掉生成期按键，此路径主要服务于 ACP / 多客户端直连。
- **终态帧契约（硬要求）**：`/compact` 不产生 assistant 消息，daemon 必须显式回终态——成功 → 终态帧 + **一行 transient 状态文本**（如 `已压缩 12 条消息`；该行不落 DB、不进 history、resume 不回放）；无可压缩内容 → 终态帧 + `无需压缩`；失败 → 错误帧。否则前端 `generating` 标志不复位、输入门禁卡死。实现参照 `/init-agent` 的 `WriteFile` 分支。
- **执行期互斥（硬要求）**：会话 `Idle` 只是**受理条件**，不足以防重入——daemon 发起压缩任务前先置会话内部 `compacting` 标志（或临时置 `Running`），任务结束（成功/失败/取消）后清除。压缩执行期内到达的第二个 `/compact` → 回 `SessionBusy`，不重复计费、不重复写 checkpoint。
- ACP 前端无斜杠命令层，V1 不提供手动压缩入口（自动压缩对 ACP 会话同样生效）。

### 4.3 Prompt 组装（checkpoint 感知视图）

```
effective_history = [摘要伪消息] + history[latest.up_to_index..]
                     ↑ 仅当存在 checkpoint；伪消息计入预算但不写入 DB
```

组装管线顺序：**锚点校验 → 视图折叠 → 剪裁层 → 预算兜底裁剪 → 工具输出截断 → 发送**。

- 锚点校验失败（§3.1）时跳过折叠，按全量历史继续后续管线；校验结果在单回合内缓存，不重复计算。

- 被 checkpoint 覆盖的消息不参与剪裁索引的候选（视图中已不存在）；剪裁索引在压缩成功后按新视图重建。
- 摘要伪消息的角色：以 user 角色注入（内容带明确「以下是此前对话的结构化摘要」前缀），保证与各 provider 的对话轮次校验兼容。
- `skip_context` 消息既不进入摘要输入，也不进入视图。

### 4.4 压缩后的账本处理

- 自动压缩发生在回合起点、首个 LLM 调用之前，账本尚未建立锚点 → 无需特殊处理。
- 手动压缩在空闲期执行，下一回合新建 `AgentLoopContext` 时锚点本就从空开始 → 无需特殊处理。
- 若未来引入回合内压缩（O2），需在压缩成功后强制清空锚点与 pending，由下一 iteration 重新估算。
- `system_tokens_override` 与压缩无关：每次回合起点都从 `prompt_snapshot` 重新查真值注入（模型切换后随之变化），压缩前后保持同一值。

## 5. 摘要输入的选择与裁剪

| 规则 | 说明 |
|---|---|
| 起点 | `prev_checkpoint.up_to_index`（无则 0）——保证前序摘要只被折叠一次 |
| 终点 | 切割点 `cut`（不含） |
| 切割点约束 | ① 必须位于回合边界（assistant 消息之后、下一个 user 消息之前）；② 不切断 tool_call/tool 配对；③ 选中点之后至少剩 `keep_recent_turns` 个完整回合，且其余量满足 `target_ratio`；不满足则向前扩大压缩范围 |
| 单条裁剪 | 每条消息序列化时截断：工具输出 ≤ 2000 字符、助手文本 ≤ 4000 字符，超出标注 `[truncated]` |
| 总量控制 | 摘要输入总量上限取「摘要模型可用窗口 × 0.6」；超限时从最旧消息开始丢弃（保留首条 user 请求与最新若干条），丢弃段以 `[N 条消息因体量省略]` 标注 |
| 多轮合并 | 摘要输入首部固定包含上一份 checkpoint summary 全文（若存在），提示模型「在旧摘要基础上增量更新」 |

**摘要模型选择（O6 决策：A）**

- 默认**跟随会话当前模型**（`summary_provider` / `summary_model` 均为空即跟随）；零配置可用，切换模型后下一次压缩自动生效，不会因硬编码默认模型不存在而开箱失败。
- 显式配置任一字段即覆盖对应维度，未配置维度继续跟随（`summary_provider` 可单独指定，`summary_model` 亦可单独指定）。
- 压缩请求的形态固定：1 个 system（角色+硬约束）+ 1 个 user（模板渲染），**不注入工具、不注入项目规则**；`temperature` 取 0（provider 不支持则忽略）。
- 实际使用的 `provider`/`model` 写入 checkpoint 的 `provider`/`model` 字段（审计），并在调试日志中输出。

**模板来源（O4 决策：A）**

- 内置常量 `DEFAULT_SUMMARY_TEMPLATE`（带版本号，如 `v1`）随二进制发布，无配置时零依赖可用。
- 覆盖：`[compaction] summary_template_path`（相对项目根，如 `.visp/compaction-summary.md`），daemon 启动时/首次使用时加载；缺失或读取失败 → 回退内置并 warning，不阻断压缩（与 `.visp/agents/*.md`、`.visp/rules/*.md` 的文件加载模式一致）。
- 模板分两段：**system 段固定**（压缩器角色 + 硬约束：只输出结构化 Markdown、不编造、保留文件路径与关键决策）+ **user 段模板**（占位符 `{prev_summary}`、`{messages}`、`{target_tokens}`、`{language}`）。用户覆盖即替换整体模板文本，不做分段合并。
- 审计：写入 checkpoint 时记 `template_version`（内置版本号或覆盖文件内容哈希前 8 位），用于排查同一会话摘要格式突变。
- 模板变更只影响后续新生成的摘要，不迁移历史 checkpoint。

## 6. 持久化与恢复

- schema 版本 7 → 8：新增 `session_checkpoint` 表（§3.1）及 `(session_id, id)` 索引，迁移为纯新增，不触碰既有表。
- `SessionStore` trait 扩展：`latest_checkpoint(session_id)`、`insert_checkpoint(...)`、`list_checkpoints(session_id)`（后者供调试/将来回滚）。
- resume 流程：`GetSession` / `JoinSession` 加载历史后取最新 checkpoint，**先做锚点指纹校验**（§3.1），通过才注入会话上下文；首次 prompt 组装即按折叠视图进行，失败则按全量历史组装并告警。
- **前端回放不变**：JoinSession 仍回放 DB 全量历史（原始消息从未被改写），checkpoint 仅影响发送给 LLM 的视图。**自动压缩不追加任何本地提示行**（O5 决策：A）——压缩对用户透明，仅记日志；手动 `/compact` 的一行状态文本由当次命令响应返回，不回放进 history。

## 7. 错误处理与并发

| 场景 | 处理 |
|---|---|
| 摘要 LLM 超时/网络错误/限流 | 本次压缩放弃，会话继续（剪裁 + overflow 兜底）；记录连续失败计数，`failure_cooldown_turns` 内不再自动尝试 |
| 摘要输出为空或超过 `max_summary_tokens` | 重试一次（提示更严格的长度约束）；仍不合格则放弃 |
| 摘要模型上下文不足（输入超窗） | 按 §5 的丢弃规则收缩后重试一次；仍失败则放弃 |
| DB 写 checkpoint 失败 | 放弃本次压缩（内存视图不变）；告警日志 |
| 同一会话并发压缩 | 会话级 `compacting` 互斥标志（受理时置位、结束清除）；自动压缩与手动压缩不会重叠 |
| 手动压缩时回合进行中 | 复用受理守卫，回 `SessionBusy` 错误帧，不解析、不排队、无 checkpoint 写入；前端提示「回合进行中，无法压缩」（O3 决策 A） |
| `/compact` 后前端未释放 generating | 视为实现缺陷：daemon 必须回终态帧（成功=终态帧 + 一行 transient 状态文本，失败=错误帧），列入验收项 |
| `summary_model` 显式指定但 `summary_max_context_tokens = 0` | 配置加载时回退为「跟随会话模型窗口」并 warning（该组合无法确定摘要窗口） |
| 会话在压缩中被删除 | 捕获并静默退出；无 checkpoint 写入 |
| 模型切换后预算变化 | checkpoint 与模型无关，保留；新模型预算更小则下回合自动再压缩（可能连续多回合压缩，属预期） |
| 恢复/组装时 `up_to_index` 越界或边界指纹不符 | 视为 checkpoint 失效：忽略并告警（含期望/实际指纹），回退全量历史，清空剪裁锚点，下回合重新压缩（同边界 UPSERT 覆盖） |
| 同一边界重复压缩 | UPSERT 覆盖，`prev_checkpoint_id` 重指向当前最新；不产生重复记录 |
| 摘要模板覆盖文件缺失/不可读 | 回退内置模板 + warning，压缩正常进行（不阻断） |
| 摘要模板损坏（占位符缺失等） | 组装前校验必需占位符，缺失则回退内置模板并 warning；不做静默拼接 |

## 8. 依赖关系

```
visp-config ──► visp-command ──► visp-tui
     │                               │
     └──► visp-context ──► visp-core ◄── visp-db（SessionStore 实现）
                                ▲            ▲
                          visp-llm           │
                                │            │
                             visp-daemon ────┘
```

- `visp-context` 不依赖 LLM：只产出「摘要输入 + prompt 文本 + 视图」，调用方负责执行。
- `visp-core` 通过 `SessionStore` trait 读写 checkpoint，不感知 SQLite。
- `visp-daemon` 是唯一同时持有 provider 装配、SessionManager 与 prompt 快照的位置，负责手动触发与状态通告。

## 9. 不做什么

- 不改写、不删除原始消息（DB 与内存均保留全量；TUI 回放行为不变）。
- 不做语义检索 / 向量库 / RAG 式历史召回。
- 不做前端回滚到 checkpoint、不做「从 checkpoint 分叉新会话」。
- V1 不做回合内（mid-loop）压缩执行：单回合溢出由剪裁层 + `ContextOverflow` 兜底，仅保留 iteration 级观测日志（O7）。
- 不做跨会话 / 项目级摘要；每个会话独立 checkpoint 链。
- 不做摘要质量自动评估或自动重写循环（仅做长度与空值校验）。
- 不做子 agent 会话的特殊处理：其独立 session 走同一机制（自动生效，无需额外设计）。

## 10. 验收标准

1. 构造超阈值会话（如 200 条消息），回合起点触发自动压缩：prompt 实际发送内容 = 摘要 + 尾部原文，原始消息不变。
2. 压缩后 `occupied`（下一次 LLM 真实 usage 锚定）显著低于 `target_ratio` 预算线，且单轮对话可正常继续。
3. 压缩后重启 visp 并 resume 会话：checkpoint 生效，首轮 prompt 仍为折叠视图；TUI 回放显示全量历史。
4. 手动 `/compact` 在空闲会话上可用；运行中调用返回 `SessionBusy`、不产生 checkpoint；成功/失败均回终态帧（成功附一行 transient 状态文本），TUI 输入门禁正常复位（不卡死）；压缩执行期内再次发起被 `compacting` 互斥拒绝。
5. 切割点永不拆分 tool_call 配对（属性测试：任意合法历史 + 任意预算参数）。
6. 摘要 LLM 失败/超时/输出超长时，会话继续正常工作，无 checkpoint 写入，退避生效。
7. 切换模型（窗口变大/变小）后 checkpoint 保留、预算按新模型重算，必要时再次压缩。
8. 连续多轮压缩产生 checkpoint 链：最新 checkpoint 摘要已包含前序摘要内容，不回退、不重复覆盖。
9. 全部压缩逻辑可离线单测（切割点、视图组装、预算判定），不依赖真实 LLM。
10. 篡改边界消息内容/角色或截断历史后，锚点校验失败：回退全量历史、告警，且同边界重新压缩能成功覆盖（UPSERT 不冲突）。
11. `system_tokens` 取自 `prompt_snapshot`：构造一个 system 极大的模型配置（system 占 available 一半以上），触发判定与实际 usage 一致（误差在一次探针校准内），且不会因低估 system 而漏触发。
12. 构造「压缩无法解困」会话（`system + 最小可压缩量 + 摘要预算 > available`）：只尝试一次压缩，失败后转降级模式，日志出现 `compaction_ineffective`，后续回合不再反复调用摘要模型。

## 11. 观测性

- 日志：触发判定（occupied/available/ratio）、切割点、覆盖条数、摘要 tokens、耗时、trigger 类型、成功/失败原因、连续压缩计数。
- iteration 级观测（O7-B）：每 iteration 前 debug 记录 `session_id / occupied / available / ratio / over_trigger`，用于评估回合内压缩的必要性；**只读不写、不改变行为**。
- 前端：自动压缩**不显示任何标记**（O5 决策：A）。手动 `/compact` 成功后输出**一行 transient 状态文本**（见 §4.2），该文本不落 DB、不进 history、resume 不回放；自动压缩与所有失败情形仅记日志。
- **反「预算停滞」观测（O8-B）**：当 `system_tokens + min_messages 最小可压缩量 + 摘要预算` 仍逼近或超过 `available` 时，压缩无法解困（摘要请求本身会超窗，或压缩后仍越阈）。此时打 `compaction_ineffective` warning（字段：`system_tokens / available / min_compressible / summary_budget`），并把会话转入**降级模式**：跳过自动压缩，仅靠剪裁层 + `ContextOverflow` 兜底，直到用户手动 `/compact`、切换模型或开启新会话。降级状态不持久化（重启后重新判定）。
- 未来可加：`/context` 类命令展示当前视图构成（摘要 N tokens + 尾部 M 条）。

## 12. 决策记录（O1–O8 全部已决策）

| 编号 | 问题 | 备选方案 |
|---|---|---|
| ~~O2~~ | 是否 V1 就做回合内压缩 | **已决策：C** —— 不做回合内执行；数据支撑后再考虑「压缩到本回合起点之前」的收敛版 B（本回合消息永不进摘要） |
| ~~O1~~ | checkpoint 锚点校验 | **已决策：B + UPSERT** —— 边界 role/内容哈希/tool_call ids 三重指纹，不符即视为无 checkpoint；同边界写入走 UPSERT（§3.1） |
| ~~O3~~ | `/compact` 在 loop 运行中的行为 | **已决策：A** —— 复用受理守卫（守卫先于命令解析），忙碌直接 `SessionBusy`；受理后置 `compacting` 互斥标志防重入；补齐无 LLM 回合命令的终态帧契约（§4.2） |
| ~~O4~~ | 摘要模板存放位置 | **已决策：A** —— 代码内置 `DEFAULT_SUMMARY_TEMPLATE` + `[compaction] summary_template_path` 文件覆盖；checkpoint 记 `template_version` 审计（§5） |
| ~~O5~~ | 压缩后前端是否显示标记 | **已决策：A** —— 自动压缩不显示、不回放本地提示行；仅手动 `/compact` 返回一行 transient 状态文本（不落库、不回放）（§4.2、§6、§11） |
| ~~O6~~ | 摘要模型是否默认跟随会话模型 | **已决策：A** —— 默认跟随，`summary_provider`/`summary_model` 显式填写才覆盖；压缩请求不带工具/规则（§3.2、§5） |
| ~~O7~~ | 自动判定时机 | **已决策：A + B** —— 执行严格在回合起点（锚点与状态安全）；每个 iteration 前仅做预算判定并 debug 记录（`session_id`/`occupied`/`available`/`ratio`/是否越阈），不触发压缩（§4.1、§11） |
| ~~O8~~ | 预算压力极端时的防护（system 巨大 / 摘要请求超窗 / 压缩后仍越阈） | **已决策：A + B** —— A：VO 判定的 `system_tokens` 来自 `prompt_snapshot` 真值注入，不用近似估算；B：压缩无法解困时记 `compaction_ineffective` 并转降级模式（跳过自动压缩，靠剪裁 + overflow 兜底），不循环烧钱（§4.1、§4.4、§11） |

## 13. 实施拆分（供 work-plan）

依赖顺序（后一波依赖前一波的公开接口）：

| 波次 | 内容 | 主要产出 |
|---|---|---|
| W1 | `visp-db` schema v7→v8：`session_checkpoint` 表 + `CheckpointRepo`（latest/insert-upsert/list）；迁移测试（纯新增、旧表不动） | 可独立测试的持久化层 |
| W2 | `visp-context::compaction` 纯逻辑：切割点选择（回合边界 + keep_recent_turns + target_ratio）、摘要输入序列化（单条裁剪 + 总量丢弃）、cut 选点属性测试 | 无 IO、无 LLM 的纯函数集 |
| W3 | 摘要 prompt 组装（内置 `DEFAULT_SUMMARY_TEMPLATE` + `summary_template_path` 覆盖 + 占位符校验 + `template_version`）；`CompactionConfig` 配置项与校验 | 模板与配置 |
| W4 | `visp-core`：`SessionStore` checkpoint 扩展、`PromptBuilder` 接受 folded view、`system_tokens` 从 `prompt_snapshot` 注入（模型切换后重取）、账本锚点重置、回合起点自动压缩编排 + 冷退避 + `compaction_ineffective` 降级 + iteration 级观测日志 | 自动压缩端到端（可 mock provider 测试） |
| W5 | `visp-daemon` + `visp-command` + `visp-tui`：`/compact` 解析、忙碌守卫（`SessionBusy`）与 `compacting` 防重入、终态帧 + 一行 transient 状态文本、resume 注入 checkpoint | 手动压缩与恢复 |

验收：§10 的 12 条全部覆盖；W2/W3/W4 逻辑可完全离线单测。
