# 真实 usage 锚定的上下文剪裁（usage-anchored context trim）

> **⚠️ 已废弃（2026-12-10）**：本文档已标记为废弃，不再作为实施依据，内容仅供历史参考。当前上下文管理相关设计见 `2026-12-10-context-pruning-design.md`（剪裁层）。

## 1. 目标

用 LLM 返回的真实 usage 替代"整段历史字符估算"作为剪裁预算的主要依据，消除估算偏差导致的剪裁过早/过晚触发；本地估算只用于两次请求之间**新追加**的消息，误差不跨请求累积。

一句话：**真实值做锚点，发送前检查剪裁，追加量计数器记账，每次请求后自动校准。**

## 2. 现状与问题

当前链路（`visp-core/src/prompt.rs:116` → `visp-context/src/lib.rs:31`）：

- 整个 history 逐条按 `ceil(bytes/4)` 估算求和，与 `budget = max_ctx − max(output, 4000) − system_est` 比较
- system 开销 = system 消息的本地估算（模板 + rules + kind 指令 + 环境上下文整体估算）
- 真实 usage（`message.actual_tokens_input/output/cache_read/cache_write`）只用于展示，不参与剪裁

问题：

1. **bytes/4 对 CJK 高估约 3 倍**（UTF-8 每字 3 字节），对长英文 prompt 低估 → 剪裁时机失真，极端时靠 API 报错兜底
2. **误差随历史增长线性累积**：整段历史都是估算值，会话越长偏差越大
3. **system 开销是估算值**，而 prompt 快照功能（`prompt_snapshot.tokens`）已经能提供探测得到的真实 system prompt token 数
4. **真实上下文大小其实已知**：每次请求的 `input + cache_read + cache_creation` 就是上次发送的完整 prompt 的真实 token 数，完全没有被利用

## 3. 核心思路：锚点 + 发送前剪裁 + 物理删除

设第 N 次请求真实发送的 prompt 总 token 为 `R_N`（= `input_tokens + cache_read + cache_creation`，来自 `UsageInfo`）。

**剪裁时机：发送请求前**。剪裁检查与剪裁动作只在**即将构建/发送下一次请求时**触发——LLM 回复到达后不做任何剪裁（回复后用户可能不再发起新请求，此时剪裁是无谓的开销）。检查时 occupancy 已经把自上次发送以来的全部新增计入，因此检查的就是"这次要发送的总量"：

**占用账本（追加量计数器）**：

```
occupancy = R_N + pending
pending（追加量计数器）：
  消息入 history 时 += 该消息已知尺寸（见下表）
  物理删除时        −= 被删消息已知尺寸
  锚点更新时        ← 0（新 R 覆盖当时全部 history，一切归零重记）
```

不变量：`R_N + pending` = 当前 system + history 占用的最优估计 = 若现在发送将发出的总量。

**自上次发送以来新增消息的尺寸来源**：

| 新增消息 | 尺寸来源 |
|---|---|
| assistant 回复 | **真实 output_tokens**（同一次 UsageInfo，流结束时已完整，同时回写 estimated_tokens） |
| tool 结果 | 估算，被 8000 字符截断封顶（≤2000 token） |
| 新 user 消息 | 估算（bytes/4），入 history 时记账 |

**注意：锚点存在时 total 不再单独加 system_tokens**——R_N 已含 system，若实现时把 system token 数再加一遍会双重计数。system token 参数仅用于锚点缺失（整段估算）路径。

剪裁判断与动作：

```
发送前：occupancy = R_N + pending
若 occupancy ≤ 预算线（available − headroom）→ 直接构建发送
否则按现有三段式策略丢旧轮次 → 物理删除被剪消息（pending 同步扣减）→ 构建发送
```

由此**常规路径下发送总量恒 ≤ 预算线 ≤ 窗口上限**，超限报错只剩最后防线一种角色。

**关于"剪裁时新材料已在 history 中"**：消息照常在产生时入 history（回复到达即入、tool 结果到达即入），不做缓冲。发送前检查时新材料自然已在 history 并已计入计数器——但三段式策略只丢旧轮次（TAIL 固定保留最近 10 条），新近材料永远在保留集内，因此剪裁结果与"先剪旧窗口、后追加新材料"完全等价。不为此等价性引入缓冲机制（缓冲会带来中断恢复、延迟入库等额外状态）。

**为什么可以物理删除**：`ctx.history` 唯一消费者是 `PromptBuilder::build`（`agent_loop.rs:282`），其余全是 push；丢弃是单调的（固定预算下剪掉的消息永远不会回来），物理删除与非破坏式重算产生的发送结果完全等价，且内存占用有界。删除发生在发送前的检查处，删除与计数器扣减在同一处完成。skip_context 已验证安全（`agent.rs:720-759` 对孤儿 tool 消息一次性标记、不可逆），物理删除与 build 时过滤等价；`cleanup_orphan_tool_uses` 的修复随物理删除持久化，可接受。

关键性质：

- **自校准**：每次请求结束后锚点重置为真实值、计数器清零，估算误差最多存活一个迭代，永不累积
- **新增估算误差占比小**：只含最近一两轮消息（tool 结果 ≤2000 token 封顶），即使偏差 2~3 倍，对总预算影响也是小百分比
- **懒触发、零空转**：检查只挂在"即将发送"这个必然发生的动作上；会话结束后不做任何剪裁工作
- **锚点退化安全**：拿不到真实 usage 时回退到现状（整段估算），行为不劣化

## 4. 模块划分

| 模块 | 职责变化 |
|---|---|
| `visp-core`（context trait / prompt / agent_loop） | `ContextTrimmer` 输入扩展为结构化参数（锚点 + 计数器）；agent_loop 维护锚点与追加量计数器（消息入 history 时同步记账），**在每次发送请求前调用 trimmer 检查**；剪裁从构建路径移到发送前，`PromptBuilder::build` 不再触发剪裁；PromptBuilder 接收真实 system token 数；错误驱动兜底匹配 `LlmError::ContextOverflow` |
| `visp-llm` | 新增 `LlmError::ContextOverflow` 变体与 `classify_api_error` 共享判定（provider 文案知识住本层），三个 provider 的 `Api` 错误出口统一走它 |
| `visp-context` | `DefaultContextTrimmer` 优先用锚点 + 计数器计算总量；锚点缺失时走现有整段估算路径 |
| `visp-daemon`（service） | 将 prompt 快照的真实 system token 数注入 agent loop 配置 |
| `visp-db` | **无改动**（锚点不持久化、不从 DB 重算，见 5.4） |

## 5. 各模块详细设计

### 5.1 锚点数据结构（visp-core）

会话运行态新增"剪裁锚点"：

- `real_prompt_tokens: Option<u32>` — 最近一次成功请求的真实 prompt 总 token（input + cache_read + cache_creation）
- `pending_append_tokens: i64` — **追加量计数器**：自锚点设定以来 history 的净变化量。消息入 history 时累加该消息已知尺寸，物理删除时扣减被删消息已知尺寸，锚点更新时清零。不变量：`real_prompt_tokens + pending_append_tokens` = 当前占用的最优估计 = 若现在发送将发出的总量

**高危实现点：计数器与 history 增删必须严格同步**。history 写入收敛为两个入口，计数器随之更新，禁止旁路直接 push：

- `commit_message()`：12 处业务消息的统一提交入口（落库先行 → 成功后记账 + push）
- `push_ephemeral()`：2 处临时 steering 消息的入口（记账 + push，不落库）

入口设计、落库先行等价性论证、失败控制流统一、迁移清单见前置文档 **`2026-12-06-history-commit-entry-refactor-design.md`**（独立实施、先行验收）。本设计在其收敛后的入口上挂载计数器记账（追加累加 / 删除扣减），`cleanup_orphan_tool_uses` 删除点同批挂账。

漏记追加会使 occupancy 低估 → 剪裁过晚 → 超窗；多扣删除同样低估。这是本设计唯一的高危实现点。

锚点存活于 agent loop / session 运行态，**不持久化**（见 5.4）。

### 5.1.1 assistant 消息尺寸回写（estimated_tokens 语义升级）

usage 到达时，将该次 assistant 消息的 `estimated_tokens` 用真实 `output_tokens` 覆盖（仅内存中的消息对象；DB 侧 `actual_tokens_output` 列本就存有真实值，不重复回写）。

`estimated_tokens` 字段语义由此升级为"**该消息的已知最优尺寸**"：assistant 消息是真实值，tool / user 消息是估算值。trimmer 与计数器记账均使用该字段，无需区分来源。

注意：`output_tokens` 可能包含未入库的隐藏推理 token（o 系 reasoning），以它作为 assistant 消息尺寸会偏大——安全方向（宁多剪），且每次请求自校准，不处理。

### 5.2 真实 prompt token 的口径（关键决策）

`UsageInfo.input_tokens` 不含 cache（openai 语义）。剪裁关心的是"实际发送的上下文大小"，因此锚点 = `input + cache_read + cache_creation`。三者任一缺失按 0 处理；三者全缺（provider 不上报 usage）→ 锚点为 None。

各 provider 的 usage 到达时机不同（Anthropic 在 `message_start` / `message_delta`，OpenAI 系仅在最后一个 chunk，部分 profile 完全不上报），但锚点更新统一放在**流正常结束后**，此时无论哪种 provider usage 均已可用。

### 5.3 system prompt token 来源（优先级）

1. **真实值**：prompt 快照表 `tokens` 列（探测所得，按 provider/model/cwd 键）——daemon 侧在构建 agent loop 配置时查快照并注入
2. **回退**：现有 system 消息本地估算（快照不存在 / 探测失败 / 模型刚切换还没建快照）

注意：快照 tokens 含探测问题本身的几个 token 开销，忽略（误差 <0.1%）。

### 5.4 会话恢复（restart / resume）

不持久化锚点，也**不从 DB 重算**——锚点与计数器是运行态账本，DB 里是全量历史。恢复时锚点置 None、计数器清零，加载完整历史走整段估算（现状行为），首次请求后自校准。代价仅重启后第一次检查用估算，一轮即消失。

### 5.5 锚点与计数器更新时机

- 每次请求**流正常结束且 usage 有效** → `real_prompt_tokens ← R_N`、`pending ← 0`（此刻 history 恰为上次发送集合，R 精确覆盖全部）
- **usage 无效（全 0）/ 缺失 / 流中断 / 请求失败** → 锚点与计数器均保持不动：刚发送内容的真实大小未知，旧 R + 计数器仍是对占用的最优估计（旧 R 覆盖旧发送集合，计数器记着其后的增删）
- **模型切换**（ConfigUpdate）：锚点置 None、计数器清零（旧模型的 token 数对新模型无意义），同时 system token 改查新模型的快照；首个请求回来后锚点自动重建。**切换到更大上下文模型时被剪掉的消息不恢复**（决策 A：DB 里有但选择不回灌，找回意义有限；窗口保持现状）

### 5.6 ContextTrimmer 接口演进（visp-core / visp-context）

`trim` 的入参从四个散参数演进为一个结构化输入，包含：

- history（已过滤 skip_context）
- 锚点（真实 prompt tokens），可缺省
- 追加量计数器当前值
- max_context_tokens、output 预留（沿用现有启发式：`max(output_tokens, 4000)`，封顶 75%）
- system token 数（真实值或估算值，由调用方决定，trimmer 不关心来源）

`DefaultContextTrimmer` 计算逻辑：

```
锚点存在：total = 锚点 + 计数器
锚点缺失：total = history 整段逐条估算（现状路径）
预算线 = available − headroom
total ≤ 预算线 → 原样返回
超出 → 现有三段式（HEAD 5 + TAIL 10 + drop_old_turns + keep_head_and_tail 兜底）
       选出保留集，返回保留集与被删消息的已知尺寸
       调用方物理删除被删消息（计数器同步扣减）→ 构建 → 发送
```

三段式策略本身不动，只换"总量怎么算"。增量部分每轮有界（tool 结果 ≤8000 字符截断 + 单条 user 消息），估算误差对触发时机的影响可忽略。

### 5.7 估算器职责（已收缩，口径问题影响面极小）

估算器负责两类对象：tool 结果（被上下文层 8000 字符截断封顶，估算上限约 2000 token）与新 user 消息（入 history 时按 bytes/4 估算记账）。assistant 消息用真实 output_tokens。`bytes/4` 对 CJK 的高估是安全方向（宁多剪不超限），且只作用于这两类小对象——维持现有算法不动。

### 5.8 触发语义（关键修订）

剪裁检查与剪裁动作的唯一触发点是**即将构建/发送请求前**：

- **LLM 回复到达后不检查、不剪裁**：回复只做两件事——入 history（计数器累加真实 output_tokens）、回写 estimated_tokens。回复后用户可能不再发起新请求，此时剪裁是无谓开销；检查懒触发地挂在"即将发送"上，会话空闲期零剪裁动作
- **检查即发送总量**：occupancy = 锚点 + 计数器，已包含自上次发送以来的全部新增（assistant 真实 / tool、user 估算），无需单独的"待追加"项；超预算先剪后发，发送总量恒 ≤ 预算线
- **tool 循环内每次请求前都检查**：一轮多工具调用时，每次构建请求前都过一遍检查，轮内累积的工具结果不会漏检
- **headroom = max(available × 10%, 2500)**（随模型上下文大小伸缩，小上下文模型有 2500 token 下限保护），作为估算误差的缓冲
- **usage 有效性判定：`input + cache_read + cache_creation > 0` 才可用**——DB 实测 z-ai / deepseek 系 flash 模型约 10% 的流式 tool_call 响应返回 usage 全 0（`provider_metadata` 中 `input_tokens: 0`），若误当有效值会使锚点塌缩为 ~0、剪裁永不触发。全 0 / 缺失 → 锚点与计数器保持不动（见 5.5），新增 assistant 消息尺寸退化为估算（受 output reserve 约束，有界）
- **错误驱动兜底（最后防线）**：provider 返回 context length 超限错误时，强制剪裁到最小安全集并自动重试一次。识别方式：`visp-llm` 新增 `LlmError::ContextOverflow` 变体与 `classify_api_error` 共享判定（模式匹配各家超限文案：Anthropic `prompt is too long` / OpenAI 系 `maximum context length`、`context_length_exceeded` 等，宽松兜底 `context length` / `too many tokens`），三个 provider 的 `Api` 错误出口统一走它；agent_loop 只匹配变体，不做字符串匹配。误判代价仅多剪一次重试，漏判代价是用户直接见报错，故匹配放宽。该兜底覆盖检查点之外的残余场景（计数器同步缺陷、provider 口径差异、估算严重低估），不引入新估算；重试成功后锚点以真实 usage 立即重建、计数器清零，仍失败则按现有 `LlmApi` 上报

## 6. 核心数据流

```
请求 N 发送 → 流正常结束（usage 有效）
  └→ 锚点 ← R_N；计数器 ← 0（此刻 history = 上次发送集合，R 恰好覆盖全部）
  └→ 该次 assistant 消息 estimated_tokens ← 真实 output_tokens（内存回写）
  └→ assistant 回复入 history；计数器 += output_tokens（不检查、不剪裁）
  └→ 每条 tool 结果到达 → 入 history；计数器 += est（不检查、不剪裁）
  └→ 【发送请求 N+1 前】occupancy = R_N + 计数器
       ≤ 预算线 → 直接构建发送
       超出 → 三段式剪裁 → 物理删除被删消息（计数器扣减）→ 构建发送
  └→ usage 回来 → 锚点重置、计数器清零（自校准）

轮次结束（最终回复，无 tool call）：
  └→ 回复入 history、计数器累加，到此为止——不检查、不剪裁
  └→ 用户下次发起新请求时，发送前检查才会触发
```

## 7. 边界情况

| 场景 | 行为 |
|---|---|
| 会话首次请求（无锚点） | 整段估算（现状行为），计数器不参与 |
| provider 不上报 usage | 锚点恒 None，整段估算（现状行为） |
| 流中断 / 请求失败 / usage 全 0 | 锚点与计数器均保持（旧 R + 计数器仍是最优估计） |
| 模型切换 | 锚点置 None、计数器清零；system token 换新模型快照；被剪消息不恢复（决策 A，不回灌） |
| 会话恢复 | 锚点置 None、计数器清零，整段估算，首次请求后自校准 |
| 子 agent | 每个 agent loop 实例独立锚点与计数器，天然隔离 |
| 锚点真实值 < 窗口估算值（provider 计数差异） | 以真实值为准（信任 provider）；真实值偏松保护，但每次请求自校准 |
| trim 扣减用估算尺寸的偏差（bytes/4 对 CJK 高估 → 多扣 → occupancy 短期低估） | 有界且下次发送自校准；headroom 缓冲 + 超限兜底覆盖 |
| 快照 tokens 为 NULL（探测失败） | system 走本地估算回退 |
| provider 返回 usage 全 0（z-ai / deepseek 系约 10%，DB 实测） | 视为不可用，锚点与计数器保持；新增 assistant 尺寸退化为估算（受 output reserve 约束，有界） |
| context 超限报错 | 强制剪裁到最小安全集 + 重试一次（§5.8 最后防线） |

## 8. 明确不做

- 不改 message 表 / session 表结构，visp-db 零改动（锚点不持久化、不重算）
- 不做 DB 回灌（模型切换到更大上下文时被剪消息不恢复，决策 A）
- 不做精确 tokenizer（tiktoken 等）——新增估算继续用轻量启发式
- 不处理序列化口径差异（本地按消息对象序列化估算 vs provider 按 wire 数据计数，微小出入，自校准吸收）
- 不处理中途改 rules / 日期翻转导致的 system 快照滞后（偏差有界，被 headroom 吸收）
- 不改三段式剪裁策略本身（HEAD/TAIL/drop_old_turns/兜底逻辑不动）
- 不做 trim 扣减的精确化（直接用已知最优尺寸扣减，偏差自校准吸收）
- 不为"剪裁时新材料是否已入 history"引入缓冲机制（三段式 TAIL 保证新近材料保留，两种时序剪裁结果等价）
- 不动 prompt 快照功能（只读其 tokens 列）
- 不做跨会话的 token 统计聚合（此前已明确放弃）

## 9. 验收标准

1. 有真实 usage 的会话：剪裁决策基于 `真实锚点 + 计数器`，且每次请求后锚点与 provider 返回一致（自校准可验证）
2. 无 usage / 新会话 / 模型刚切换 / 重启恢复：行为与现状完全一致（回退路径回归测试）
3. 剪裁发生后 `ctx.history` 与计数器保持同步（追加累加、删除扣减、锚点更新清零可验证），后续检查的 occupancy 以锚点真实值为基
4. system prompt token 使用快照真实值（有快照时），无快照回退估算
5. 既有剪裁测试全部适配通过；新增单元测试必须包含：
   - **触发时机用例**：剪裁检查仅发生在发送请求前；LLM 回复到达后无剪裁动作（含轮次结束场景）；usage 全 0 时锚点与计数器保持
   - **计数器同步用例**：追加累加 / 物理删除扣减 / 模型切换清零；`agent_loop.rs` 全部 14 处 history 写入点迁移验收——12 处业务消息走 `commit_message()`（含落库）、2 处临时 steering 消息走 `push_ephemeral()`（含补赋 estimated_tokens）、`cleanup_orphan_tool_uses` 删除走带记账入口，无旁路残留（入口收敛本身的前置重构用例见 `2026-12-06-history-commit-entry-refactor-design.md` §6）
   - **常规路径不超窗用例**：mock provider 断言每次发送的估算总量 ≤ 预算线
6. 中文会话不再因 bytes/4 高估而过早剪裁（锚点场景下估算仅作用于 tool 结果与 user 消息，误差不影响触发时机）
7. headroom = max(available × 10%, 2500)，随模型上下文伸缩
8. context 超限报错触发强制剪裁 + 重试一次，重试成功后会话继续正常工作
