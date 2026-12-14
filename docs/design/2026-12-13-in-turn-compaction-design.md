# Visp 回合内上下文压缩（In-Turn Compaction）详细设计

> 前置：`docs/design/2026-12-12-context-compaction-design.md`（回合起点压缩，已实现）。该设计 §4.1 O2 明确将回合内执行留作后续评估，并指出收敛变体的方向——本设计即该后续。
> 依据：`docs/learn/opencode-token-efficiency/04-compaction.md`（OpenCode v1/v2 压缩对照）、`docs/learn/coding-agent-context-compaction.md`。
>
> 行号锚定：引用行号锚定于当前 HEAD（2026-12-13），后续以符号名为准。

## 1. 目标

当**回合进行中**（agent loop 的 iteration 循环内）上下文占用越过触发线时，在不中断回合的前提下回收上下文，使回合得以继续，而不是依赖 `ContextOverflow` 兜底（清空全部工具输出重试一次）这种破坏性更强的最后防线。

一句话：**回合内压缩是「临时折叠」——把本回合较早 iteration 的工具输出与助手文本摘要为一份回合内伪消息，仅影响本回合后续请求的发送视图，不落 DB、不写 checkpoint、不改原始消息。**

### 1.1 为什么回合起点压缩不够

| 场景 | 回合起点压缩 | 本设计 |
|---|---|---|
| 历史前缀过大 | ✅ 回合起点折叠 | 不重复处理 |
| 本回合产生大量工具输出（长回合、doom loop 边缘、大文件读取连击） | ❌ 回合起点时这些消息还不存在 | ✅ iteration 间触发 |
| 子 agent（task 工具）整个生命周期是一个超长回合 | ❌ 子 agent 跳过自动压缩 | ✅ 唯一有效的摘要保护 |
| 窗口爆掉 | — | 降低 `ContextOverflow` 兜底触发概率 |

现有回合内防线只有两层：每次 iteration 的 trimmer 裁剪（确定性、无摘要能力）与 `ContextOverflow` 兜底（`agent_loop.rs:528`，清空全部工具输出后重试一次——信息损失不可控且只有一次机会）。本设计在两者之间插入一层「有损但可控」的摘要回收。

### 1.2 与现有机制的关系

| 机制 | 作用 | 与本设计的关系 |
|---|---|---|
| 回合起点压缩（checkpoint） | 折叠历史前缀，持久化 | 互补：本设计只处理「本回合增量」，不写 checkpoint；下一回合起点压缩自然把本回合消息纳入正式摘要 |
| 剪裁层（占位符替换） | 回收 stale/duplicate 工具输出 | 先剪裁后压缩的顺序在本设计内同样成立：触发时先确认剪裁已尽力（占用测量口径已含剪裁后视图） |
| 工具输出截断（100KB / 8000 字符） | 单条上限 | 正交，先于一切 |
| `ContextOverflow` 兜底 | API 报错后清空重试 | 保留不动，仍为最后防线；本设计降低其触发概率 |
| 预算账本（锚点 + pending） | 占用测量 | 触发判断复用同一口径；折叠后按折叠量扣减（§5.4） |

### 1.3 设计原则

1. **临时性（核心原则）**：回合内折叠不产生任何持久化状态。DB、checkpoint、TUI 回放完全不受影响；回合结束（正常/取消/出错）后折叠自然消失。
2. **锚点安全**：持久化 checkpoint 的 `up_to_index` 锚点语义（`compaction-design.md` §3.1）不被触碰。回合内折叠走独立的内存视图通道，与 checkpoint 折叠串联但不混用。
3. **回合边界不破坏**：折叠切割点只能落在 iteration 边界（一批 tool 结果之后、下一条 assistant 消息之前），绝不拆分 assistant(tool_calls) 与 tool 结果的配对；本回合的 user 请求消息永不进入折叠。
4. **确定性外围 + LLM 内核**：触发判定、切割点选择、折叠量记账全部确定性可单测；只有摘要正文生成依赖 LLM。
5. **失败不中断回合**：摘要调用失败/超时/取消 → 本次折叠放弃，回合照常继续，由既有防线兜底；不重试烧钱。

## 2. 模块划分

```
visp-core     （中改）agent loop：iteration 级触发判定、TurnFold 视图应用、账本扣减；
                     InTurnCompactor trait 定义（摘要执行器接口）
visp-context  （小改）compaction 子模块：iteration 边界切割点选择、回合段摘要输入组装
                     （复用现有 build_summary_input 参数化扩展）
visp-daemon   （小改）实现 InTurnCompactor trait（复用 compactor.rs 的 provider 调用与
                     输出校验例程）；装配注入
visp-config   （小改）[compaction] 新增回合内子段配置
```

不新增 crate。理由与回合起点压缩设计相同：逻辑量级小、与 agent loop 耦合紧密。

### 2.1 各模块职责

| 模块 | 职责 |
|---|---|
| `visp-core`（agent loop） | ① `setup_iteration` 前置判定：占用越线且允许 → 发起回合内压缩；② 维护 `TurnFoldState`（内存折叠状态）；③ 组装视图时按「checkpoint 折叠 → 回合内折叠」串联；④ 折叠成功后扣减账本；⑤ 每回合的次数/冷却守卫 |
| `visp-core`（trait） | `InTurnCompactor`：输入回合段消息 + 预算约束，输出摘要文本；纯接口，不含 LLM 细节 |
| `visp-context::compaction` | ① `select_turn_cut_point`：在本回合消息中选 iteration 边界切割点（保留最近 N 个 iteration 不折叠）；② `build_turn_summary_input`：回合段序列化（user 请求原文 + 助手文本/工具输出按上限裁剪），复用现有摘要输入的截断与总量控制规则 |
| `visp-daemon` | `DaemonInTurnCompactor`：渲染摘要模板（复用内置模板）→ 调 provider（非流式、temperature 0、无工具）→ 校验输出（非空、≤ 上限，失败重试一次）→ 返回摘要文本与 usage。复用 `compactor.rs` 既有例程，不复制逻辑 |
| `visp-config` | `[compaction.in_turn]` 配置段：开关、触发比例、保留 iteration 数、每回合次数上限、摘要 token 上限、最小触发 iteration |

## 3. 核心数据设计

### 3.1 TurnFold 与回合内守卫状态（均为内存态，不入 DB）

守卫状态（次数/冷却）**独立于折叠结果存放**：首次折叠成功前 `fold` 为 `None`，但失败冷却与次数计数必须已生效，二者不能同生命周期。

`AgentLoopContext` 新增 `turn_fold_state: TurnFoldState`：

| TurnFoldState 字段 | 说明 |
|---|---|
| `fold` | `Option<TurnFold>`，折叠结果（下表） |
| `compactions_done` | 本回合已成功折叠次数（失败不计入，由冷却字段约束） |
| `last_failure_iteration` | 最近一次失败发生的 iteration 号（冷却用） |

| TurnFold 字段 | 说明 |
|---|---|
| `up_to_index` | 折叠边界：`history[turn_start+1..up_to_index)` 已被本回合摘要涵盖（0-based，半开区间；索引空间与 checkpoint 相同的内存 history；本回合 user 消息 `history[turn_start]` 永不在范围内） |
| `summary` | 摘要正文 |
| `summary_tokens` | 摘要估算 token（组装视图时计入预算） |
| `reclaimed_tokens` | 被折叠消息的估算 token 总和（账本扣减用，§5.4） |

生命周期：回合开始时为默认值；回合结束随 `AgentLoopContext` 销毁。**不落库、不进 resume。**

### 3.2 AgentLoopContext 扩展

| 新增 | 说明 |
|---|---|
| `turn_start_index` | 回合入口处记录：本回合 user 消息 push 前的 `history.len()`（主 agent）；子 agent 的初始 prompt 已在 history 中，取 `0`。所有回合内索引计算的基准 |
| `turn_fold_state` | `TurnFoldState`（§3.1） |
| `in_turn_compactor` | `Option<Arc<dyn InTurnCompactor>>`；未注入（如测试、或 `apply_to_sub_agents = false` 时的子 agent ctx）则回合内压缩整体跳过 |

回合内配置随既有 `ctx.compaction: CompactionPolicy` 下发：`CompactionPolicy` 新增 `in_turn: InTurnPolicy` 子段（含 §3.4 全部字段），不新增 ctx 字段。

### 3.3 视图组装（串联折叠）

```
view = [checkpoint 摘要伪消息] + history[cp_idx..turn_start]              ← 既有 checkpoint 折叠
     + [turn 摘要伪消息] + history[turn_start..up_to_index)               ← 本回合 user 消息（永不折叠）
     + history[turn_fold.up_to_index..]                                  ← 本设计新增（仅当 turn_fold 存在）
```

即：turn 段 = 回合摘要伪消息 + 本回合 user 消息 + 切割点之后的全部消息（`[turn_start..up_to_index)` 恒等于单条 user 消息，因折叠范围从 `turn_start+1` 开始）。

- 两段折叠串联应用，各自独立校验：checkpoint 段沿用既有边界指纹校验；turn 段无需指纹（内存状态，索引与 history 同生命周期，不存在 resume 错位问题）。
- **checkpoint 校验失败回退全量历史时，turn 折叠仍照常应用**（turn 索引空间不受 checkpoint 失效影响）：视图退化为 `[turn 摘要伪消息] + history[turn_start..up_to_index) + history[up_to_index..]`。
- turn 摘要伪消息以 user 角色注入（与 checkpoint 伪消息同规约，内容前缀标明「本回合已完成工作的阶段性摘要」），保证 provider 对话轮次校验兼容。**相邻双 user 消息（伪消息 + 本回合 user 消息）不是新兼容性问题**：checkpoint 折叠上线后「摘要伪消息 + 下一回合 user 消息」已产生同样的相邻结构，各 provider 均已验证兼容。
- 被折叠的消息不进入剪裁索引候选（视图中不存在），与 checkpoint 折叠行为一致。
- `skip_context` 消息既不进摘要输入也不进视图（既有规则不变）。

### 3.4 配置（`[compaction.in_turn]`）

| 配置 | 默认 | 说明 |
|---|---|---|
| `enabled` | true | 总开关；关闭后行为与现状完全一致 |
| `apply_to_sub_agents` | true | 子 agent 回合（task 工具）同样生效——子 agent 无回合起点压缩，这是其唯一摘要保护 |
| `trigger_ratio` | **0.80** | 占用率超过 `available × trigger_ratio` 触发；高于回合起点的 0.75，因为回合内触发的时机成本更高（打断进行中的工作流、中途打爆 prompt cache），只在更接近危险时介入。0.80 为保守取值：为「单次 iteration 并行多个大工具输出」的占用突刺多留余量 |
| `min_iteration` | 3 | iteration 号小于该值不触发（回合刚起步时增量小，摘要收益低） |
| `keep_recent_iterations` | 2 | 至少保留最近 N 个 iteration 的完整消息不折叠（保证模型看得见「刚刚做了什么」） |
| `max_per_turn` | 2 | 每回合最多执行次数；达上限后本回合不再触发（防「折叠→仍越线→再折叠」循环） |
| `max_summary_tokens` | 1500 | 回合内摘要正文上限（小于回合起点压缩的 2000：摘要覆盖面小） |
| `failure_cooldown_iterations` | 5 | 失败后跳过的 iteration 数 |

预算口径与回合起点压缩同源（`available = max_context − max_output − system_tokens`；`occupied = 锚点 + pending`，无锚点时全量估算），不新建第三份公式。`system_tokens` 沿用 `ctx.system_tokens_override`（回合起点已注入快照真值）。

配置真源为 `visp-config`（加载/合并/校验/持久化均对齐它），经 `CompactionPolicy.in_turn` 下发到 core。`daemon.toml` 示例（全部字段可省略，缺省取上表默认值）：

```toml
[compaction.in_turn]
enabled = true
apply_to_sub_agents = true
trigger_ratio = 0.80
min_iteration = 3
keep_recent_iterations = 2
max_per_turn = 2
max_summary_tokens = 1500
failure_cooldown_iterations = 5
```

校验规则与 `[compaction]` 主段一致（比例 ∈ (0, 1)、计数字段非负），非法值在 visp-config 加载期报错，不静默回退。

## 4. InTurnCompactor trait（摘要执行器接口）

visp-core 定义、daemon 实现注入，与 `ContextTrimmer` / `TurnStartHook` 同一注入模式。理由：回合内压缩的执行点在 `run_agent_loop` 内部（core），而 LLM 调用与 provider 依赖归 daemon（crate 边界约束：daemon 唯一直接使用 AI 模型）。

接口语义：

- **输入**：回合段摘要输入（user 请求 + 待折叠消息的序列化文本）、目标 token 上限、语言约定。
- **输出**：摘要正文 + 本次调用的真实 usage（诊断用，不持久化）。
- **约束**：非流式（或收集到结束帧）、`temperature = 0`、不注入工具、不注入项目规则；超时复用 `[compaction] timeout_secs`；取消复用本会话 `CancellationToken`，取消即失败返回。
- **失败语义**：任何失败（超时/网络/输出不合格/重试后仍不合格）返回错误，由 core 决定放弃；执行器内部最多重试一次（与回合起点压缩的输出校验重试一致）。

摘要模板**复用**回合起点压缩的内置模板（`DEFAULT_SUMMARY_TEMPLATE`）与覆盖文件机制，不新增第二套模板：摘要小节（目标/约束/已完成/进行中/决策/代码事实/错误/下一步）对本回合片段同样适用，仅 `prev_summary` 传空（二次折叠时传上一份回合内摘要，§5.3）、提示语标注「以下为本回合内已完成工作的片段」。模板版本审计对回合内折叠无意义（不持久化），不记录。

### 4.1 接口类型

| 类型 | 字段 | 说明 |
|---|---|---|
| `TurnSummaryRequest` | `turn_user_request: String`、`segment: String`（序列化后的待折叠消息）、`prev_turn_summary: Option<String>`、`target_tokens: u32` | core 组装；序列化规则在 visp-context |
| `TurnSummary` | `text: String`、`input_tokens: u32`、`output_tokens: u32` | usage 仅诊断日志用，不持久化 |
| `InTurnCompactor` | `async fn summarize(&self, req: TurnSummaryRequest, cancel: &CancellationToken) -> Result<TurnSummary, CompactionError>` | daemon 实现；`CompactionError` 复用回合起点压缩的错误类型 |

## 5. 触发与执行流程

### 5.1 触发点：`setup_iteration` 前置判定

```
iteration 循环（每次 LLM 调用前）
 → setup_iteration
      · 取消检查 / 限制检查（既有，不变）
      · 【新增】回合内压缩判定：
          前置门槛：in_turn_compactor 已注入 ∧ enabled ∧ iteration ≥ min_iteration
                    ∧ compactions_done < max_per_turn ∧ 不在失败冷却
          占用测量：occupied = 锚点 + pending − 已折叠回收 + 摘要占用（§5.4）
          触发条件：occupied > available × trigger_ratio
      · 触发 → 执行折叠例程（§5.3）→ 成功则更新 turn_fold_state.fold 并扣减账本
      · 折叠视图组装（checkpoint 折叠 ∘ turn 折叠）→ PromptBuilder → trimmer → 发送
```

- 触发判定在视图组装**之前**，这样折叠收益立即体现在本次请求中。
- 剪裁层在 trimmer 内照常工作，顺序天然满足「先剪裁（每次 build 都做）后压缩（越线才做）」。
- 取消检查先行：用户取消时直接走既有取消路径，不发起摘要调用。

### 5.2 切割点选择（`select_turn_cut_point`）

在 `[turn_start_index + 1, history.len())` 范围内（跳过本回合 user 消息）选择：

- **iteration 块定义**：一个块 = 一条 assistant 消息 + 其全部 tool 结果 + 期间插入的 ephemeral 消息。已核实 doom-loop 警告在 assistant(tool_calls) 落库之后、本轮 tool 结果落库之前 push（`agent_loop.rs:1418` 位于工具执行之前），截断续传提示在无工具调用的 assistant 文本之后 push（`agent_loop.rs:2415`）——**ephemeral 消息永远位于块内部，天然不可能是切割点**，无需额外的隔离规则。
- **候选点**：块边界——某个块全部消息之后、下一条 assistant 消息之前。
- **硬约束**：① 不拆 tool_call/tool 配对（块定义已保证）；② 不折叠本回合 user 消息；③ 切割点之后至少保留 `keep_recent_iterations` 个完整块。
- **选择策略**：从**最旧**候选点向后扫描，取第一个满足「折叠后预估占用 ≤ `available × target_ratio`（沿用回合起点压缩的 target_ratio）」的切割点——即**达标前提下折叠量最小**的方案，保留尽可能多的近期原文；扫到最新候选点仍不达标 → 放弃本次，不强制折叠（交由 trimmer / overflow 兜底）。
- 无候选点（如整个回合尚未形成完整块）→ 不触发。

### 5.3 折叠例程

1. `select_turn_cut_point` 选切割点；`None` → 放弃（仅 debug 日志）。
2. `build_turn_summary_input` 序列化 `[turn_start+1, cut)` 消息：user 请求原文置首（截断保护），助手文本 ≤ 4000 字符、工具输出 ≤ 2000 字符（与既有摘要输入同一套常量），总量控制沿用「摘要模型窗口 × 0.6」（窗口值取 `ctx.compaction.summary_max_context_tokens`，为 0 时跟随会话模型窗口——与回合起点压缩同源）与最旧优先丢弃规则。
3. **二次折叠链**：若 `turn_fold_state.fold` 已存在（本回合第二次折叠），摘要输入首部包含上一份回合内摘要全文，提示模型「在旧摘要基础上增量更新」（与回合起点压缩的多轮合并规则同构）。不这样做会导致第二次摘要丢失第一次折叠的内容。
4. 调用 `InTurnCompactor` 生成摘要；失败 → 放弃，记录 `last_failure_iteration` 进入冷却。
5. 校验通过 → 构造 `TurnFold`（`up_to_index = cut`；`reclaimed_tokens` 为**累计值** = `[turn_start+1, cut)` 全部被折叠消息的估算 token 和——二次折叠时自然包含首次折叠的量；`summary_tokens` = 新摘要估算值；`compactions_done += 1`）。二次折叠的账本净变化 = `−(cut1..cut2) 新增折叠量 + (S2 − S1)`：旧摘要伪消息不在 history 中、不属于「被折叠消息」，其占用由新摘要**替换**而非叠加（§5.4 公式按累计值计算，天然正确）。
6. 账本扣减（§5.4）；debug 日志记录 `session_id / iteration / occupied_before / occupied_after / folded_messages / summary_tokens`。

执行期间不持有跨 await 的锁；`ctx` 为 loop 独占可变借用，与既有 commit/push 路径无并发冲突（同一会话禁止并发第二个 loop 的既有约束不变）。

### 5.4 账本扣减

折叠后下一请求的实际占用下降，但锚点（上次请求的真实 usage）与 pending（其后追加量）仍按旧视图计账。锚点在每次成功响应后自校准并清零 pending（`agent_loop.rs:2195` → `record_usage_anchor`），不变量 `anchor + pending = 若现在发送的总量估计` 成立。处理：

- **有锚点路径**：无需精确区分「锚点已包含 / 锚点后追加」（账本未记录锚点时刻的 history 长度，精确拆分既不可行也无必要）。扣减规则：从 `pending_append_tokens` 优先扣减，不足部分从锚点占用中扣减，总计恰好扣掉本次净回收量。估算误差只影响下一次触发的判定精度：下一次成功响应后锚点自校准并清零 pending（`agent_loop.rs:2195` → `record_usage_anchor`，按折叠后视图的真实 usage 重算），误差随之消除。
- **净占用口径**：折叠同时向视图新增摘要伪消息，其 `summary_tokens` 计入占用。下一次触发判定使用 `occupied = anchor + pending − 净回收 + summary_tokens`。
- **无锚点路径**（锚点为 `None`，如开局连续流错误）：占用本就按折叠后视图整段估算，被折叠消息已不在视图中，**无需任何扣减**，天然正确。
- 估算口径差异（锚点为真实 usage、折叠量为 chars/4 估算）与既有账本哲学一致（真实锚点 + 估算增量），不做换算修正。
- 扣减后占用若仍超触发线 → 下一 iteration 可再次触发，受 `max_per_turn` 与 `keep_recent_iterations` 约束收敛。

### 5.5 已知代价：prompt cache 失效

回合内折叠改变请求前缀，会使 provider 的 prompt cache 在回合中途失效，剩余 iteration 的请求按无缓存价格重算前缀（且回合起点压缩同样有此代价，只是发生在回合边界、cache 本就近冷）。这是「窗口安全 vs cache 成本」的显式取舍：触发线 0.80 高于回合起点的 0.75，即尽量少介入；`max_per_turn = 2` 限制重写次数。若占用最终仍爆窗，overflow 兜底同样会重写整个请求——提前折叠并不增加总的重写次数上限，只是把重写时点提前。V1 接受此代价，不做 cache 感知的折叠时机优化（如等待 cache 断点）。

### 5.6 与 ContextOverflow 兜底的关系

保留不动。回合内压缩降低其触发概率，但两者不联动（V1 不做「overflow 时先试摘要」的升级路径）：overflow 兜底是同步、零成本、确定性的，摘要调用在 API 已报错的现场引入第二次 LLM 调用，失败面变大，收益不确定。

### 5.7 回合结束

- 正常结束 / 出错 / 取消：`turn_fold_state` 随 ctx 销毁，无任何清理动作。
- 被折叠的消息在 DB 中完好；下一回合起点压缩的摘要输入自然覆盖它们（位于 `prev_checkpoint.up_to_index` 之后），正式摘要接替临时摘要。
- 回合内折叠与 checkpoint 折叠的索引空间一致（同一 `ctx.history`），下一回合 ctx 重建后 `turn_fold_state` 不存在，无残留引用。

## 6. 错误处理

| 场景 | 处理 |
|---|---|
| 摘要超时/网络错误/限流 | 放弃本次折叠，回合继续；`failure_cooldown_iterations` 内不再尝试 |
| 摘要输出为空/超限 | 执行器内重试一次（更严格长度约束）；仍失败 → 放弃 |
| 摘要输入超摘要模型窗口 | 沿用既有「最旧优先丢弃」收缩后重试一次；仍失败 → 放弃 |
| 可折叠量不足（切割点返回 None） | 放弃，不强制；交由 trimmer / overflow 兜底 |
| 达到 `max_per_turn` | 本回合不再触发，仅 debug 日志 |
| 用户取消 | 取消检查先行；摘要调用中取消 → 立即返回失败，不写任何状态（回合本身将在下一次取消检查终止） |
| `in_turn_compactor` 未注入 | 回合内压缩整体跳过（行为与现状一致），不影响回合起点压缩 |
| 子 agent | `apply_to_sub_agents = true` 时同样生效；子 agent 无 checkpoint，视图 = `[turn 摘要伪消息] + history[turn_start..up_to_index) + history[up_to_index..]`（`turn_start = 0`，`history[turn_start]` 即任务初始 prompt，永不折叠） |
| 折叠后仍越线且次数用尽 | 不再触发；trimmer 兜底裁剪 + overflow 兜底接手（现状行为） |
| checkpoint 边界指纹校验失败回退全量 | turn 折叠不受影响，照常应用（§3.3） |
| 无有效 usage 锚点（连续流错误） | 占用按折叠后视图整段估算，无需扣减（§5.4 无锚点路径） |

## 7. 依赖关系

```
visp-config ──► visp-context ──► visp-core ◄── visp-daemon（实现 InTurnCompactor 并注入）
                                    ▲
                              visp-llm（经 daemon）
```

- `visp-core` 新增 trait 与 agent loop 集成；对 `visp-context` 新增纯逻辑函数的依赖为单向。
- `visp-daemon` 的 `DaemonInTurnCompactor` 复用 `compactor.rs` 的 provider 调用、输出校验、模板渲染例程；装配点与 `TurnStartHook` 相邻（`main.rs` 注入处）。
- `visp-agent`（orchestrator）仅随 `start_loop_*` 签名新增 compactor 透传参数（两处调用点：主 agent `orchestrator.rs:585`、子 agent `orchestrator.rs:979`），无逻辑改动；`apply_to_sub_agents` 的判定在 core 内依据 `ctx.agent_kind` 完成，orchestrator 不感知该开关。

## 8. 不做什么

- **不持久化**：不写 checkpoint、不写 DB、不新增 schema 版本。
- **不改 overflow 兜底**：`call_llm_with_overflow_fallback` 行为不变，不做联动升级。
- **不改回合起点压缩**：触发线、切割点、摘要模板、checkpoint 语义全部不动。
- **不做跨回合记忆**：回合内摘要不进入下一回合的任何视图（下一回合由正式 checkpoint 摘要覆盖）。
- **不做前端提示**：与自动压缩的 O5 决策一致，全程静默，仅日志。
- **不做手动触发**：`/compact` 语义不变（仍要求会话空闲）。
- **V1 不做 provider 原生压缩对接**（OpenCode v2 的加密 checkpoint 等）。

## 9. 验收标准

1. 长回合模拟：构造单回合多 iteration、工具输出巨大的测试会话，占用越线后下一请求的视图包含回合摘要伪消息且被折叠消息不再发送；原始 history 与 DB 内容不变。
2. 配对完整性：任意折叠切割点前后，assistant(tool_calls) 与 tool 结果要么同在视图、要么同被折叠，无孤儿 tool 结果（复用 `cleanup_orphan_tool_uses` 前置断言）；ephemeral 消息（doom-loop 警告、续传提示）不落在任何切割点上。
3. 本回合 user 消息永不进入折叠范围（含摘要输入）。
4. 账本一致性：有锚点时折叠后下一 iteration 的占用测量 = `anchor + pending − 净回收 + summary_tokens`；无锚点时按折叠后视图整段估算且不重复扣减；`max_per_turn` / 冷却 / `min_iteration` 守卫各自生效，且守卫在首次成功折叠前即可约束（失败冷却独立于 `fold` 存在）。
5. 失败路径：摘要失败（超时/不合格/取消）时回合正常继续，视图不变，冷却生效；连续失败不产生重复 LLM 调用风暴。
6. 二次折叠链：同回合第二次折叠的摘要输入包含上一份回合内摘要；`reclaimed_tokens` 为累计值（含首次折叠量），账本净变化 = `−新增折叠量 + (新摘要 − 旧摘要)`，旧摘要占用被替换而非叠加；两次折叠后视图只有一份（最新的）回合摘要伪消息。
7. 子 agent：`apply_to_sub_agents` 开关两种取值下行为正确；开启时子 agent 超长回合同样受益（`turn_start_index = 0` 路径）。
8. checkpoint 串联：存在 checkpoint 时两段折叠视图正确拼接；checkpoint 指纹校验失败回退全量时 turn 折叠仍生效；`turn_fold_state` 在回合结束后无残留（下一回合 resume 重建 ctx 后视图回到 checkpoint 折叠 + 全量尾部）。
9. 配置校验：`in_turn` 子段缺省时全部取默认值；`enabled = false` 时行为与现状逐字节一致。
10. 既有测试全绿：`cargo test --workspace`、clippy `-D warnings`、fmt check。
