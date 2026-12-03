# 真实 usage 锚定的上下文剪裁（usage-anchored context trim）

## 1. 目标

用 LLM 返回的真实 usage 替代"整段历史字符估算"作为剪裁预算的主要依据，消除估算偏差导致的剪裁过早/过晚触发；本地估算只用于两次请求之间的**增量**消息，误差不跨请求累积。

一句话：**真实值做锚点，内存窗口物理剪裁到"上次发送集合"，估算只算新增，每次请求后自动校准。**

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

## 3. 核心思路：锚点 + 物理剪裁窗口

设第 N 次请求真实发送的 prompt 总 token 为 `R_N`（= `input_tokens + cache_read + cache_creation`，来自 `UsageInfo`）。

**内存窗口物理剪裁**：每次构建 prompt 后，将 `ctx.history` 替换为实际发送的 history 部分——被剪掉的消息从内存物理删除（DB 仍保留完整历史，是真源）。由此窗口恰好等于"上次发送集合"：

```
第 N+1 次 prompt = system（重建，内容视为不变，见 §8 已知限制）
                 + 窗口全部内容（system + 窗口的真实总量 R_N 已知，锚点整体覆盖）
                 + 窗口新增消息（见下表）
```

**注意：锚点存在时 total 不再单独加 system_tokens**——R_N 已含 system，若实现时把 system token 数再加一遍会双重计数。system token 参数仅用于锚点缺失（整段估算）路径。

| 时机 | 窗口新增的消息 | 尺寸来源 |
|---|---|---|
| tool 循环内（assistant 回复后紧接下一次请求） | assistant 回复 + tool 结果 | assistant = 真实 output_tokens（同一次 UsageInfo）；tool 结果 = 估算，被 8000 字符截断封顶（≤2000 token） |
| 用户发起新一轮（tool 循环结束后） | 新 user 消息 | **不计入触发计算**（真实 token 数发送前不可知，由 headroom 覆盖） |

剪裁判断：

```
total = R_N + Σ(新增消息已知尺寸)
若 total ≤ 阈值（available − headroom）→ 不剪裁
否则按现有三段式策略丢旧轮次 → 构建后物理删除被剪消息
```

为什么可以物理删除：`ctx.history` 唯一消费者是 `PromptBuilder::build`（`agent_loop.rs:282`），其余全是 push；丢弃是单调的（固定预算下剪掉的消息永远不会回来），物理删除与非破坏式重算产生的发送结果完全等价，且消除"锚点前/中/后"三段记账、内存占用有界。skip_context 已验证安全（`agent.rs:720-759` 对孤儿 tool 消息一次性标记、不可逆），物理删除与 build 时过滤等价；`cleanup_orphan_tool_uses` 的修复随物理删除持久化，可接受。

关键性质：

- **自校准**：每次请求结束后锚点重置为真实值，估算误差最多存活一个迭代，永不累积
- **新增估算误差占比小**：只含最近一两轮消息（tool 结果 ≤2000 token 封顶），即使偏差 2~3 倍，对总预算影响也是小百分比
- **锚点退化安全**：拿不到真实 usage 时回退到现状（整段估算），行为不劣化

## 4. 模块划分

| 模块 | 职责变化 |
|---|---|
| `visp-core`（context trait / prompt / agent_loop） | `ContextTrimmer` 输入扩展为结构化参数（含锚点）；agent_loop 在每次请求结束后更新锚点；**构建后将 `ctx.history` 替换为实际发送集合（物理删除被剪消息）**；PromptBuilder 接收真实 system token 数；错误驱动兜底匹配 `LlmError::ContextOverflow` |
| `visp-llm` | 新增 `LlmError::ContextOverflow` 变体与 `classify_api_error` 共享判定（provider 文案知识住本层），三个 provider 的 `Api` 错误出口统一走它 |
| `visp-context` | `DefaultContextTrimmer` 优先用锚点计算总量；锚点缺失时走现有整段估算路径 |
| `visp-daemon`（service） | 将 prompt 快照的真实 system token 数注入 agent loop 配置 |
| `visp-db` | **无改动**（锚点不持久化、不从 DB 重算，见 5.4） |

## 5. 各模块详细设计

### 5.1 锚点数据结构（visp-core）

会话运行态新增"剪裁锚点"：

- `real_prompt_tokens: Option<u32>` — 最近一次成功请求的真实 prompt 总 token（input + cache_read + cache_creation）
- `window_len_at_anchor: usize` — **发送集合长度（不含本次 assistant 回复）**。不变量：窗口 `[0..window_len)` 恰为第 N 次请求实际发送的 history，锚点覆盖范围 = system + 该窗口（R_N 是 system + 窗口的真实总量）。usage 在流中到达（`agent_loop.rs:588`），早于 assistant 消息 push（`agent_loop.rs:875`）；**实现时必须在 assistant 入 history 之前记录长度**（若实现点在 push 之后，须减去本次新增消息数）。边界划错（把 assistant 划入覆盖范围）会使 total 少算 output 大小 → 剪裁过晚 → 超限，这是本设计唯一的高危实现点

锚点存活于 agent loop / session 运行态，**不持久化**（见 5.4）。

### 5.1.1 assistant 消息尺寸回写（estimated_tokens 语义升级）

usage 到达时，将该次 assistant 消息的 `estimated_tokens` 用真实 `output_tokens` 覆盖（仅内存中的消息对象；DB 侧 `actual_tokens_output` 列本就存有真实值，不重复回写）。

`estimated_tokens` 字段语义由此升级为"**该消息的已知最优尺寸**"：assistant 消息是真实值，tool / user 消息是估算值。trimmer 无需区分来源，逐条求和即可。

注意：`output_tokens` 可能包含未入库的隐藏推理 token（o 系 reasoning），以它作为 assistant 消息尺寸会偏大——安全方向（宁多剪），且每次请求自校准，不处理。

### 5.2 真实 prompt token 的口径（关键决策）

`UsageInfo.input_tokens` 不含 cache（openai 语义）。剪裁关心的是"实际发送的上下文大小"，因此锚点 = `input + cache_read + cache_creation`。三者任一缺失按 0 处理；三者全缺（provider 不上报 usage）→ 锚点为 None。

### 5.3 system prompt token 来源（优先级）

1. **真实值**：prompt 快照表 `tokens` 列（探测所得，按 provider/model/cwd 键）——daemon 侧在构建 agent loop 配置时查快照并注入
2. **回退**：现有 system 消息本地估算（快照不存在 / 探测失败 / 模型刚切换还没建快照）

注意：快照 tokens 含探测问题本身的几个 token 开销，忽略（误差 <0.1%）。

### 5.4 会话恢复（restart / resume）

不持久化锚点，也**不从 DB 重算**——"上次发送集合"的边界无法从完整历史恢复（剪裁决策不落库，DB 里是全量）。恢复时锚点置 None，加载完整历史走整段估算（现状行为），首次请求后自校准。代价仅重启后第一次构建用估算，一轮即消失。

### 5.5 agent_loop 锚点更新时机

- 每次请求收到 `UsageInfo` 且流正常结束 → 更新锚点（真实值 + 发送集合长度，**不含本次 assistant 回复**，见 5.1 不变量）
- 流中断 / 无 usage → 锚点保持上一次成功请求的值（仍有效：下次 prompt ⊇ 上次 prompt 的前缀）
- **模型切换**（ConfigUpdate）：锚点失效置 None（旧模型的 token 数对新模型无意义），同时 system token 改查新模型的快照；首个请求回来后锚点自动重建。**切换到更大上下文模型时被剪掉的消息不恢复**（决策 A：DB 里有但选择不回灌，找回意义有限；窗口保持现状）

### 5.6 ContextTrimmer 接口演进（visp-core / visp-context）

`trim` 的入参从四个散参数演进为一个结构化输入，包含：

- history（已过滤 skip_context）
- max_context_tokens、output 预留（沿用现有启发式：`max(output_tokens, 4000)`，封顶 75%）
- system token 数（真实值或估算值，由调用方决定，trimmer 不关心来源）
- 锚点（真实 prompt tokens + 覆盖到的 history 长度），可缺省

`DefaultContextTrimmer` 计算逻辑：

```
锚点覆盖部分 = 窗口 [0..anchor.window_len) → 真实值 R_N（None 时：整段按现有逐条估算）
新增部分     = 窗口 [anchor.window_len..) → 逐条已知尺寸求和（estimated_tokens 已是
             "已知最优尺寸"：assistant 为真实 output_tokens，tool 为估算，截断口径不变）
total = 锚点覆盖部分 + 新增部分
阈值  = available − headroom
total ≤ 阈值 → 原样返回
超出 → 现有三段式（HEAD 5 + TAIL 10 + drop_old_turns + keep_head_and_tail 兜底），
       丢旧轮次时按各消息已知尺寸扣减；构建后 agent_loop 将 ctx.history 替换为
       实际发送集合（物理删除被剪消息）
```

三段式策略本身不动，只换"总量怎么算"。增量部分每轮有界（tool 结果 ≤8000 字符截断 + 单条 user 消息），估算误差对触发时机的影响可忽略。

### 5.7 估算器职责（已收缩，口径问题影响面极小）

估算器最终只负责一类有界对象：tool 结果（被上下文层 8000 字符截断封顶，估算上限约 2000 token）。assistant 消息用真实 output_tokens，新 user 消息不参与触发计算（由 headroom 余量覆盖）。`bytes/4` 对 CJK 的高估是安全方向（宁多剪不超限），且只作用于 tool 结果这一小对象——维持现有算法不动。

### 5.8 触发语义（关键修订）

剪裁检查在每次 LLM 回复之后语义上生效，实现上保持在构建 prompt 时计算（行为等价：情况①的下一次构建紧随 tool 结果，情况②的下一次构建发生在用户输入时，两次构建之间无其他消费者）：

- **触发条件只看真实数据**：`total = 锚点 + 锚点后 assistant（真实 output）+ 锚点后 tool 结果（估算 ≤2000）`，达到阈值（available − headroom）即丢旧轮次
- **headroom = max(available × 10%, 2500)**（随模型上下文大小伸缩，小上下文模型有 2500 token 下限保护，避免 headroom 过小被一条长 user 消息穿透），预留给锚点之后的新增内容与下一条 user 消息
- **新 user 消息不参与触发计算**。其真实 token 数在请求发出前不可知（只有 provider tokenizer 能数），任何发送前的计入都只能靠估算，与"真实值锚定"的设计原则矛盾，故明确不计入
- 返回 tool call 的 LLM 响应同样上报 usage（`agent_loop.rs:1274-1277`），锚点优先取本次 usage(N)。**usage 有效性判定：`input + cache_read + cache_creation > 0` 才可用**——DB 实测 z-ai / deepseek 系 flash 模型约 10% 的流式 tool_call 响应返回 usage 全 0（`provider_metadata` 中 `input_tokens: 0`），若误当有效值会使锚点塌缩为 ~0、剪裁永不触发。全 0 / 缺失 → 回退最近一次非零 usage，此时锚点后的 assistant 消息也退化为估算（受 output reserve 约束，有界）
- **错误驱动兜底（最后防线）**：provider 返回 context length 超限错误时，强制剪裁到最小安全集并自动重试一次。识别方式：`visp-llm` 新增 `LlmError::ContextOverflow` 变体与 `classify_api_error` 共享判定（模式匹配各家超限文案：Anthropic `prompt is too long` / OpenAI 系 `maximum context length`、`context_length_exceeded` 等，宽松兜底 `context length` / `too many tokens`），三个 provider 的 `Api` 错误出口统一走它；agent_loop 只匹配变体，不做字符串匹配。误判代价仅多剪一次重试，漏判代价是用户直接见报错，故匹配放宽。该兜底统一覆盖所有发送前不可防护的场景（超大用户粘贴、tool 结果异常、锚点口径偏差），不引入新估算；重试成功后锚点以真实 usage 立即重建，仍失败则按现有 `LlmApi` 上报

## 6. 核心数据流

```
请求 N 结束（UsageInfo 到达）
  └→ agent_loop 更新锚点 {real_prompt_tokens, window_len_at_anchor（发送集合长度，不含本次 assistant）}
  └→ 该次 assistant 消息 estimated_tokens ← 真实 output_tokens（内存回写）
请求 N+1 构建 prompt（PromptBuilder::build）
  └→ daemon 注入 system 真实 token（快照表）
  └→ trimmer：total = 锚点真实值 + 新增求和（assistant 真实 / tool 估算）；与阈值比较
  └→ 超阈值 → 三段式剪裁（策略不变）
  └→ ctx.history ← 实际发送的 history 部分（物理删除被剪消息）
  └→ 发送 → UsageInfo 回来 → 锚点重置为真实值（自校准）
```

## 7. 边界情况

| 场景 | 行为 |
|---|---|
| 会话首次请求（无锚点） | 整段估算（现状行为） |
| provider 不上报 usage | 锚点恒 None，整段估算（现状行为） |
| 流中断 / 请求失败 | 锚点保留上次成功值 |
| 模型切换 | 锚点置 None；system token 换新模型快照；被剪消息不恢复（决策 A，不回灌） |
| 会话恢复 | 锚点置 None，整段估算，首次请求后自校准（上次发送集合边界无法从 DB 恢复） |
| 子 agent | 每个 agent loop 实例独立锚点，天然隔离 |
| 锚点真实值 < 窗口估算值（provider 计数差异） | 以真实值为准（信任 provider）；真实值偏松保护，但每次请求自校准 |
| 窗口长度 < `window_len_at_anchor`（兜底强制剪裁后 / 异常） | 取用时 clamp 到窗口长度；锚点覆盖值大于实际内容 → 偏保守（多剪），安全方向 |
| 快照 tokens 为 NULL（探测失败） | system 走本地估算回退 |
| provider 返回 usage 全 0（z-ai / deepseek 系约 10%，DB 实测） | 视为不可用，回退最近一次非零 usage；锚点后 assistant 消息退化为估算（受 output reserve 约束） |
| 用户贴超大消息，发送前不可防护 | 请求超限报错 → 错误驱动兜底：强制剪裁 + 重试一次，自愈后锚点重建 |
| headroom 不足以容纳实际 user 输入 | 同上，由错误驱动兜底接管 |

## 8. 不做什么

- 不改 message 表 / session 表结构，visp-db 零改动（锚点不持久化、不重算）
- 不做 DB 回灌（模型切换到更大上下文时被剪消息不恢复，决策 A）
- 不做精确 tokenizer（tiktoken 等）——新增估算继续用轻量启发式
- 不处理序列化口径差异（本地按消息对象序列化估算 vs provider 按 wire 数据计数，微小出入，自校准吸收）
- 不处理中途改 rules / 日期翻转导致的 system 快照滞后（偏差有界，被 headroom 吸收）
- 不改三段式剪裁策略本身（HEAD/TAIL/drop_old_turns/兜底逻辑不动）
- 不动 prompt 快照功能（只读其 tokens 列）
- 不做跨会话的 token 统计聚合（此前已明确放弃）

## 9. 验收标准

1. 有真实 usage 的会话：剪裁决策基于 `真实锚点 + 真实 assistant output + tool 结果估算`，且每次请求后锚点与 provider 返回一致（自校准可验证）
2. 无 usage / 新会话 / 模型刚切换 / 重启恢复：行为与现状完全一致（回退路径回归测试）
3. 剪裁发生后 `ctx.history` 等于实际发送集合（物理删除可验证），后续构建的 total 以锚点真实值为基
4. system prompt token 使用快照真实值（有快照时），无快照回退估算
5. 既有剪裁测试全部适配通过；新增锚点更新/失效/回退与物理删除的单元测试，其中必须包含**锚点边界用例**：`window_len_at_anchor` 不含本次 assistant 回复（划错边界时 total 少算 output，剪裁过晚）
6. 中文会话不再因 bytes/4 高估而过早剪裁（锚点场景下估算仅作用于 tool 结果，误差不影响触发时机）
7. headroom = max(available × 10%, 2500)，随模型上下文伸缩
8. context 超限报错触发强制剪裁 + 重试一次，重试成功后会话继续正常工作
