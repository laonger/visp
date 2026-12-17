# OpenAI 兼容 Provider 基类-子类设计（重点：Token Usage）

日期：2026-11-13
调研依据：`docs/learn/llm-usage-reporting-vendors.md`（下称"调研文档"）

## 1. 目标

一句话：把 `openai.rs` 中散落、靠 `extra` 配置键驱动的厂商兼容逻辑，重构为
**基类（OpenAI 兼容通用实现）+ 子类（厂商 Profile）** 的结构，其中
**Token Usage 的请求开关、解析位置、累加语义、缓存字段映射** 作为一等扩展点，
使新增一个 OpenAI 兼容厂商只需实现一个 Profile，不需要触碰基类解析代码。

详细描述：

- 现状 `openai.rs`（约 1700 行）承担了请求构建、SSE 解析、usage 解析、
  reasoning 策略、重试、观测全部职责，厂商差异通过 `extra.stream_options`、
  `extra.usage_mode` 等运行时配置键注入，语义分散、无类型约束、文档化差。
- 现有子类（bigmodel / opencode / opencode-go / aliyun）均为"组合包装"，
  每个都要重复实现一遍 `LlmProvider` trait 委托样板。
- 调研文档已确认 8 个厂商 + 2 个本地推理后端的 usage 行为矩阵，是本次
  Profile 划分的直接依据。

## 2. 现状盘点

### 2.1 已有结构

| 位置 | 职责 | 问题 |
|---|---|---|
| `visp-core/provider.rs` | `LlmProvider` trait、`ChatEvent::UsageInfo/UsageDelta` | 无问题，保持不动 |
| `visp-llm/openai.rs` | OpenAI 兼容通用实现（单体） | usage 逻辑内嵌在 chunk 解析中；`UsageMode`、`stream_include_usage` 靠 extra 键解析 |
| `visp-llm/bigmodel.rs` | 组合 `OpenAiProvider`，clamp temperature | 重复 trait 委托样板 |
| `visp-llm/opencode.rs` / `opencode_go.rs` | 组合 + extra headers + reasoning 策略 | 同上；两者仅 base_url 不同 |
| `visp-llm/aliyun.rs` | chat 委托 OpenAiProvider + DashScope 原生文生图 | chat 部分本质也是"组合" |
| `visp-daemon/main.rs` + `service.rs` | `create_llm_provider` 按 protocol 字符串分发 | **同一工厂函数在两个文件重复实现**，新增 protocol 要改两处 |

### 2.2 usage 相关现状（重构焦点）

- 请求侧：`stream_options.include_usage` 默认携带，`extra.stream_options="false"` 可关。
- 解析侧：任何 chunk 中出现非 null `usage` 都会被提取（兼容官方独立用量块、
  DeepSeek/GLM 尾 chunk 形态、opencode 每 chunk 附带增量三种形态）。
- 累加侧：`UsageMode::{Cumulative, Delta}`，由 `extra.usage_mode` 决定，
  Cumulative 为默认（差分），Delta 直接累加（opencode 用）。
- 缓存字段：目前只识别 `prompt_tokens_details.cached_tokens` 与
  `usage.cache_creation_input_tokens`；DeepSeek 的
  `prompt_cache_hit_tokens` / `prompt_cache_miss_tokens`、Kimi 的
  `cache_write_tokens` 尚未映射。
- cost：识别 usage 内 `cost` 与帧顶层 `cost`（opencode 字符串数字）。

## 3. 模块划分

```
visp-llm/
├── openai/                      # 基类模块（由单文件升级为目录）
│   ├── mod.rs                   # OpenAiProvider 基类：请求构建、SSE、重试、观测
│   ├── profile.rs               # OpenAiCompatProfile trait（扩展点定义 + 默认实现）
│   ├── usage.rs                 # RawUsage / UsageAccumulator（累加语义，与厂商无关）
│   └── profiles/                # 子类：每个厂商一个文件
│       ├── openai_official.rs   # OpenAI 官方
│       ├── ark.rs               # 火山方舟（豆包）
│       ├── dashscope.rs         # 阿里百炼兼容模式（吸收现 aliyun.rs 的 chat 部分）
│       ├── opencode.rs          # opencode zen 网关（吸收现 opencode.rs / opencode_go.rs）
│       ├── deepseek.rs          # DeepSeek
│       ├── bigmodel.rs          # 智谱 GLM（沿用现 bigmodel.rs 文件名）
│       ├── kimi.rs              # 月之暗面
│       └── generic.rs           # 未知网关兜底（= 现状 openai 行为）
├── aliyun.rs                    # 仅保留 DashScope 原生文生图，chat 委托 dashscope profile
├── anthropic.rs                 # 不动
└── factory.rs                   # protocol → provider 的唯一工厂（从 daemon 移入）
```

### 3.1 基类 `OpenAiProvider`（openai/mod.rs）

职责（保持现状能力不变）：

- 请求体构建（messages/tools/temperature/max_tokens/reasoning 等）
- SSE 字节流解析（复用 `streaming.rs`）
- chunk → `ChatEvent` 的通用映射（text delta、tool_calls、reasoning_content）
- usage 事件的**累加与发射**（调用 Profile 取原始 usage，自己负责差分/累加）
- 重试、取消、观测 span（gen_ai.usage.* 记录不变）

重试**不暴露为 Profile 扩展点**（D16）：现状各厂商无重试差异实证
（429/5xx 退避、reasoning 400 剥除重发均为基类通用逻辑），保持基类
固定实现；真遇到厂商差异再加 `should_retry` 类钩子是向后兼容的
小改动，不预留。

基类持有 `profile: Box<dyn OpenAiCompatProfile>`（或泛型参数，见 §6 决策 D1）。
基类是唯一实现 `LlmProvider` 的地方；**子类不再写 trait 委托样板**，
子类 = 一个实现 Profile trait 的类型 + 一个构造函数。

### 3.2 扩展点 trait `OpenAiCompatProfile`（openai/profile.rs）

围绕 usage 定义五个扩展点，全部有默认实现（默认 = OpenAI 官方行为）：

1. **usage 请求开关** `usage_request_options()`：
   **纯"请求参数"语义**（D9）：只描述请求里发什么 usage 参数，不暗示
   响应形态（响应由提取阶段自适应，见扩展点 2 / D8）。三种取值：
   - `StreamOptions`：带 `stream_options.include_usage=true`
     （OpenAI/Kimi/DeepSeek/vLLM/llama.cpp）
   - `ChunkIncludeUsage`：带 `chunk_include_usage=true`（Ark 专属参数，
     响应变为逐 chunk 累计快照）
   - `None`：不带参数（GLM、opencode zen、Command Code——不携带，
     避免严格网关 400；响应无 usage）
   默认：`StreamOptions`。
   原依赖 extra 键 `stream_options` 的运行时覆盖随本次重构删除
   （已知厂商由 Profile 声明，generic 未知网关默认携带，遇 400 时
   由用户改用已知厂商 Profile 或提交新 Profile，见 D3）。

2. **usage 提取** `extract_chunk_usage(chunk)`：
   从单个 SSE chunk 中提取原始用量（`RawUsage`：input/output/cache_read/
   cache_creation/cost 五个归一化字段 + `raw_usage` 原始透传字段，
   字段尚未解释语义）。`raw_usage` 原样保留厂商 usage 对象（JSON），
   供扩展点 4 的映射阶段读取厂商私有字段，也用于排障日志；
   归一化字段在提取阶段**字段缺失一律填 0**（D6，B 方案）：总量字段
   （input/output）各厂商必报；cache 细分字段"未报"与"报 0"在数值上
   不区分，但对统计无实际影响（均不增加 cache 值）。若未来出现必须
   区分"未报"的厂商，再升级为 `Option<u32>` 或双类型。
   注意：提取阶段 cache 两字段**恒为 0**，由扩展点 4 统一填写（D7）。
   默认实现同时兼容调研文档的
   形态 A（`choices: []` 独立用量块）与形态 B（尾内容 chunk 挂 usage），
   以及 opencode 的帧顶层 `cost` 非标准帧。**逐块提取、次数不限**：
   对"每个 chunk 均挂 usage"的流（如 Ark `chunk_include_usage`）同样
   适用，累加器按 `usage_semantics` 逐块解释，基类无"只处理一次"假设
   （现状代码已验证）。因此 Ark 子类无需重写提取，只声明
   `usage_request_options = ChunkIncludeUsage`（D8、D9）。
   子类仅在默认实现覆盖不了时重写（重写时同样必须填充 `raw_usage`）。

3. **累加语义** `usage_semantics()`：`Cumulative`（差分，默认）或
   `Delta`（直接累加，opencode 用）。`Cumulative` 指每 chunk 的 usage
   是"从请求开始的累计总量"，累加器逐 chunk 差分（差分对 running-total
   流稳健：中间 chunk 缺 usage 时，相邻两次 seen 总量的差即期间消耗，
   最终值收敛于最后一块快照）。Ark `chunk_include_usage` 使用
   `Cumulative`：其累计快照与该语义天然适配，调研文档"勿逐块相加"
   指勿误用 `Delta` 语义。若未来出现"快照值不可靠、需只取末值且不发射
   中间 UsageDelta"的厂商，再考虑新增 `Snapshot` 变体（YAGNI）。

4. **缓存字段映射** `map_cache_fields(raw_usage: &Value) -> (u32, u32)`：
   输入限定为 `raw_usage` 原始 JSON（D7：cache 字段单一来源，提取阶段
   恒填 0，仅此方法填写 cache_read / cache_creation，结构上杜绝重复
   累加）。返回 `(cache_read, cache_creation)`：
   - DeepSeek：`prompt_cache_hit_tokens` → cache_read（`cached_tokens` 为别名）
   - Kimi：`prompt_tokens_details.cached_tokens` → cache_read、
     `cache_write_tokens` → cache_creation
   - GLM：`cached_tokens` → cache_read
   默认：`prompt_tokens_details.cached_tokens` → cache_read。

   **口径不变量（B1，重叠口径）**：`input` 保持厂商原始总量
   （OpenAI 体系的 `prompt_tokens`，含缓存命中与写入部分），即
   `input = cache_read + cache_creation + 未缓存部分`；
   `cache_read` / `cache_creation` 是 `input` 的细分观测值，
   任何加总统计（成本、限额、TUI 汇总）不得在 `input` 之外再叠加
   cache 两字段，避免重复计数（llama.cpp 的 `total_tokens` 同理已含
   cached tokens）。精确计费（如写缓存加价）在 cost 统计层用 cache
   单价折算，不修改 `input` 口径。

5. **cost 提取** `extract_cost(chunk, response_headers) -> Option<f64>`：
   **独立函数**（D10）：opencode 只需重写此一函数即可适配其 cost 位置，
   无需复制 input/output 提取逻辑。基类在提取管线中调用，结果填入
   `RawUsage.cost`。输入为整个 chunk + 响应头（cost 位置因厂商而异，
   `opencode.allowance` 头是潜在补充来源）。默认实现与现状一致
   （openai.rs:544/569）：帧顶层 `cost` 优先，其次 usage 内 `cost`，
   均缺失返回 None。cost 为单值（流末尾出现一次），基类取最后一次
   非 None 值覆盖，无需差分。`opencode.allowance` 头为调研文档中的
   扩展项，现状代码未实现，留作 opencode 子类的后续增强。

非 usage 扩展点（现有能力平移，保持 trait 单一但分组清晰）：

6. **reasoning 回传策略** `reasoning_echo_policy()`（现
   `ReasoningEchoPolicy`，默认 `Passthrough`，与现状一致）：
   - `Passthrough`：assistant 消息原样透传（有 `reasoning_content`
     就带，没有就不带）；
   - `FillMissing`：若同批请求中至少一条 assistant 消息带
     `reasoning_content`，则为所有缺失该字段的 assistant 消息补
     空字符串 `""`；整批都没有则一条不加。只影响 assistant 消息
     （openai.rs:110-134）。opencode 子类显式声明此策略
     （opencode zen 对 reasoning 回传不一致间歇性 400）。
   配套恢复逻辑独立于策略、基类保留：400 且响应体含
   `reasoning_content` + `must be passed back` 时，剥除全部
   assistant 的 `reasoning_content` 重发一次（仅一次，重发不再
   应用 FillMissing，openai.rs:95-101、1601）。
7. **请求体修正** `adjust_request_body(body)`（无 config 参数，D11）：
   只做与 config 无关的厂商强制修正——bigmodel 的 temperature clamp
   [0,1]、厂商固定私有参数注入等。extra 的用户参数透传在
   `build_openai_request` 完成，两者职责分离：透传是"用户配什么发
   什么"，adjust 是"厂商强制要求什么"。Profile 方法一律不接触
   config（与 `usage_request_options()` 一致）；若未来出现依赖
   config 的真实用例，加参数是向后兼容的小改动。
   **执行顺序（D15）**：extra 透传先（构建过程中）、adjust 后
   （作用于构建完成的 body），键冲突时厂商赢——修正存在的意义是
   保证请求合法，现状 clamp 即无条件生效（bigmodel.rs:51-53 操作
   类型化字段，extra 白名单不含 temperature，现状零冲突，平移后
   语义一致）。
8. **额外请求头** `extra_headers(config: &LlmConfig)`：基类在**构建
   每个请求时**调用（用户决策，2026-11-14 复审），子类返回该请求的
   完整额外头。per-session 值（opencode 的 `x-opencode-session` ←
   `config.session_id`）由此获取；session_id 缺失时子类跳过该头
   （现状 openai.rs:1391-1403 的行为语义保留）。现状 `{session}`
   占位符机制删除——值解析在子类内直接完成，无需占位符。
   这是唯一接收 per-session config 的 Profile 方法（D11 修订）。
9. **默认 base_url** `default_base_url()`：返回 `Option`，统一解析
   规则：config.base_url 优先 → Profile 默认 → 均无则报必填错。
   opencode 子类按 `config.protocol` 自选两个默认端点之一
   （`opencode` / `opencode-go`，见 §3.3 映射表）；其余厂商默认
   `None`，必填校验不放松。
10. **非流式 usage 提取** `extract_response_usage(response)
    -> Option<RawUsage>`（属 usage 组，D13）：默认实现为标准映射
    （`prompt_tokens` / `completion_tokens` /
    `prompt_tokens_details.cached_tokens` + Anthropic 风格回退 +
    `usage.cost`），字段映射函数与流式提取共用（流式
    openai.rs:546-570 的映射抽为公共函数）。**注意**：现状代码
    无非流式 chat 路径（openai.rs 仅 `chat_stream` 与图片生成的
    `image_generate`），此扩展点为将来非流式路径接入预留；当前
    无调用方、无子类覆盖，默认实现即预期最终行为。

### 3.3 子类（openai/profiles/*）

每个子类只声明与默认行为的差异，预期差异极小：

| 子类 | 差异点（依据调研文档） |
|---|---|
| `openai_official` | 无差异（默认行为即它） |
| `ark` | `usage_request_options = ChunkIncludeUsage`（固定逐块累计模式，D9）；其余同默认 |
| `dashscope` | 兼容模式同默认；原生协议（文生图）不走本基类，留在 aliyun.rs |
| `opencode` | `usage_request_options = None`；`usage_semantics = Cumulative`（网关 usage 形态不稳定：仅末帧单值 / 每帧快照，差分收敛）：重写 `extract_cost`（帧顶层 `cost`；`opencode.allowance` 头为后续扩展）；`reasoning_echo = FillMissing`；extra headers |
| `deepseek` | 同默认（形态 B 已被默认 extract 兼容）；缓存映射加 `prompt_cache_hit_tokens` |
| `bigmodel` | `usage_request_options = None`（无需也不携带 stream_options）；temperature clamp [0,1]（吸收现 bigmodel.rs） |
| `kimi` | 同默认；缓存映射加 `cache_write_tokens` → cache_creation |
| `generic` | 无差异，等价 `openai_official`，供用户自配 base_url 的未知网关使用 |

**初始实现范围（用户决策）**：上表子类**全部创建**（含 generic）。
generic 注册新 protocol 字符串 `generic`（用户自配未知网关的显式
声明），`openai` 字符串仍映射 `openai_official`。实测依据分级：
`openai_official` / `bigmodel` / `dashscope` / `opencode` 有现状代码实证；
`ark` / `deepseek` / `kimi` / `generic` 依据调研文档、**未经实测**，
子类文件头注明，行为异常时以实测修正为准。

`opencode` 与 `opencode-go` 合并为 `opencode` 一个子类 + 两个默认 base_url 常量
（两者行为一致，仅端点不同，调研文档已确认）；子类构造时从
`config.protocol` 自选默认 base_url（D12 精神）。

**协议字符串映射表**（现状字符串全部保留，存量配置不受影响）：

| 现状 protocol | 新子类 |
|---|---|
| `openai` | `openai_official` |
| `bigmodel` | `bigmodel`（沿用现文件名，无重命名 churn） |
| `opencode` / `opencode-go` | `opencode` |
| `aliyun` | `dashscope` profile + aliyun.rs 薄包装（见下） |

**aliyun 薄包装例外**：dashscope 的文生图走 DashScope 原生接口
（异步任务 + 轮询，现状 aliyun.rs:59-158），与基类通用 image_generate
（openai.rs:1421）不同，不纳入 Profile 扩展点。aliyun.rs 保留一个
薄包装 provider（`config.image_generation` 时走原生 image，否则 chat
委托持有 dashscope profile 的基类实例）——这是"子类不写 trait 委托
样板"规则的**唯一例外**，包装层不含其他逻辑。

### 3.4 工厂 `factory.rs`

- 唯一的 `create_llm_provider(config) -> Arc<dyn LlmProvider>`，从
  `visp-daemon/main.rs` 与 `service.rs` 的两份重复实现收敛到 visp-llm。
- 内部为 `protocol → fn(&LlmModelConfig) -> Box<dyn Profile>` 的统一注册表
  （构造签名一致，工厂对子类的 config 需求零知识，见 D12）；
  daemon 两处调用点改为调用工厂。
- `extra` 键 `stream_options` / `usage_mode` **删除**：重构后已知厂商行为
  全部由 Profile 代码声明，两个键丧失价值；`extra` 仅保留请求体参数
  透传用途（`tool_choice` / `top_p` 等，走 `build_openai_request`）。

## 4. 核心数据流

```
SSE bytes
  → SseEvent（streaming.rs，不变）
  → chunk JSON
  → profile.extract_chunk_usage(chunk)      ── 扩展点 2 ─┐
  → profile.extract_cost(chunk, headers)    ── 扩展点 5   │ RawUsage（未解释语义）
  → UsageAccumulator.push(raw)              ◄────────────┘
       按 profile.usage_semantics()（扩展点 3）差分或累加
  → ChatEvent::UsageDelta（流中增量，行为不变）
  → 流结束：ChatEvent::UsageInfo（最终值，行为不变）
  → span 记录 gen_ai.usage.*（不变）
```

请求侧：

```
build_request_body
  → profile.usage_request_options()（扩展点 1）决定是否带 stream_options
  → profile.adjust_request_body()（扩展点 7）做厂商修正
  → profile.extra_headers(config)（扩展点 8）
```

对上层（visp-core agent_loop）完全无感：`ChatEvent` 语义、UsageInfo/
UsageDelta 的发射时机与现值均不变。

## 5. 依赖关系

- `visp-core`（trait 与事件）不改动。
- `visp-llm` 内部：profiles 依赖 profile.rs + usage.rs；基类依赖 profile.rs；
  factory 依赖全部 profiles。
- `visp-daemon`：删除两份工厂实现，改为依赖 `visp_llm::factory`。
- `visp-config`：`LlmConfig.extra` 键语义收窄——删除 `stream_options` /
  `usage_mode` 两个 usage 覆盖键，`extra` 仅用于请求体参数透传
  （文档需同步更新键的适用范围）。

## 6. 关键设计决策（待讨论）

- **D1 基类持有 Profile 的方式**：`Box<dyn OpenAiCompatProfile>`（运行时多态，
  工厂友好）vs 泛型参数（零开销但工厂需 enum 分发）。建议 Box<dyn>：
  profile 方法每 chunk 只调用一次，动态分发开销可忽略。
- **D2 RawUsage 字段语义**：提取阶段不解释语义（只取数），解释阶段
  （映射 + 累加）统一在基类，保证"提取"与"解释"分离，避免子类重写时
  引入语义错误。RawUsage 额外携带 `raw_usage` 原始透传字段（厂商
  usage 对象原样 JSON），供映射阶段读取厂商私有字段与排障日志使用。
- **D6 RawUsage 缺失字段填 0**：字段缺失一律填 0，不引入
  `Option<u32>`/双类型。总量字段各厂商必报；cache 细分字段"未报"与
  "报 0"不区分，对统计无实际影响。
- **D7 cache 字段单一来源**：提取阶段 cache 两字段恒为 0，仅
  `map_cache_fields(raw_usage)` 填写（含 OpenAI 标准格式也走默认映射），
  结构上杜绝"默认提取 + 子类映射"双重填充导致的重复累加。
- **D8 默认提取逐块提取、次数不限**：默认 `extract_chunk_usage` 对
  "每 chunk 均挂 usage"的流（Ark `chunk_include_usage`）天然适用，
  累加器逐块差分、无"只处理一次"假设；Ark 子类只声明请求侧
  `usage_request_options = ChunkIncludeUsage`，不重写提取。
- **D9 usage_request_options 纯请求参数语义；Ark 固定 ChunkIncludeUsage**：
  枚举只描述"请求发什么 usage 参数"（`StreamOptions` / `ChunkIncludeUsage`
  / `None`），不暗示响应形态——响应由默认提取自适应，避免"不带参数但
  响应有 usage"（Ark 默认模式）无法表达的语义冲突。Ark 实现固定使用
  `ChunkIncludeUsage`（始终请求逐块累计模式，不依赖其默认模式的
  `stream_options` 兼容性，后者未经实测确认）。
- **D10 cost 提取独立函数**：`extract_cost(chunk, headers) -> Option<f64>`
  保持独立扩展点，基类在提取管线中调用并填入 `RawUsage.cost`；
  opencode 的重写面仅此一函数（帧顶层 cost），不复制 input/output
  提取逻辑。默认实现帧顶层优先、usage 内回退（与现状 openai.rs:544/569
  一致）；cost 为流末尾单值，取最后一次非 None 覆盖，无需差分。
  `opencode.allowance` 头为调研文档扩展项（现状未实现），留作后续
  增强；已在 opencode.rs 构造函数处留 `TODO(visp)` 标记（含实现
  位置提示），本次重构不实现。
- **D11 Profile 方法不接触构造期配置**：Profile 方法不接触
  `LlmModelConfig`（构造期配置），操作构造时捕获的状态；
  **唯一例外**：`extra_headers(config: &LlmConfig)` 接收 per-session
  配置——session_id 等随会话变化的值在请求时才可得（扩展点 8）。
  其余方法（`usage_request_options()`、`adjust_request_body(body)`）
  均无 config 参数。config 的消费集中在基类请求构造与工厂创建
  两处。extra 用户参数透传在 `build_openai_request`，与 adjust 的
  "厂商强制修正"职责分离。
- **D12 Profile 构造函数统一接收 LlmModelConfig，子类自取所需**：
  构造签名统一为 `new(config: &LlmModelConfig)`（工厂输入即此类型，
  含 protocol / api_key / base_url / provider），工厂注册表为统一的
  `protocol → fn(&LlmModelConfig) -> Box<dyn Profile>` 映射，工厂对
  子类的 config 需求零知识。每个子类在构造时自取所需字段
  （opencode 取 protocol 以选默认 base_url），捕获为实例字段。
  **注意**：per-session 的 `LlmConfig`（含 session_id）不在构造时
  可得——依赖 per-session 值的扩展点见扩展点 8（请求时调用）。
  Profile 为 per-client 实例（随 provider 创建，生命周期一致），
  非全局单例。若未来子类需要新 LlmModelConfig 字段，只改该子类
  构造函数，工厂与基类零改动。
- **D13 非流式 usage 提取为预留扩展点**：现状无非流式 chat 路径，
  `extract_response_usage` 先行声明（用户决策），默认实现与流式
  共用字段映射函数；待非流式路径实现时接入，不为其预写死逻辑。
- **D14 ProviderMetadata 记录 protocol 与 provider**（用户决策）：
  `ProviderMetadata`（visp-core/src/provider_metadata.rs）新增
  `protocol: String` 与 `provider: String` 两个字段，取值来自
  `LlmModelConfig.protocol` 与 `LlmModelConfig.provider`（后者缺省
  时回落为 protocol，config.rs:199-202）；由基类在响应完成时填写
  （provider 构造时从 LlmModelConfig 捕获），anthropic 侧同样处理。
  两字段均 `#[serde(default)]` 以兼容存量消息（旧数据反序列化时为
  空串）。按厂商统计用量从此可直接基于存量消息进行。
- **D3 extra 不覆盖 Profile 行为**：extra 键 `stream_options` / `usage_mode`
  随本次重构删除——重构后已知厂商行为全部由 Profile 代码声明，两个键
  丧失价值；generic 未知网关走默认行为，遇严格网关 400 时由用户改用
  已知厂商 Profile 或提交新 Profile。`extra` 仅保留请求体参数透传用途
  （`tool_choice` / `top_p` 等，与 Profile 扩展点无关）。
- **D4 opencode/opencode-go 合并**：合并为 `opencode` 子类，protocol 字符串保留
  两个（工厂映射到同一 Profile、不同默认 base_url），用户配置不破坏。
- **D5 input/cache 口径（B1，重叠口径）**：`input` = 厂商原始总量
  （含缓存命中与写入），不变量 `input = cache_read + cache_creation +
  未缓存`；cache 两字段是细分观测值，加总统计不得在 input 之外叠加。
  选择理由：对全部 OpenAI 兼容厂商零换算、零回归（TUI 现状即此口径），
  且 Anthropic 的互斥口径不在本次改动范围，B2（互斥口径）需 Kimi 换算
  且仍无法对齐 Anthropic。精确计费在 cost 统计层折算。

## 7. 不做什么

- 不支持 Responses API（`/v1/responses`）——另行设计，本次仅 Chat Completions。
- 不改动 Anthropic provider 的 usage 与请求逻辑（非 OpenAI 兼容体系；
  D14 的 protocol/provider 记录除外，该改动仅填元数据字段）。
- 不改动 `ChatEvent` / `LlmProvider` trait 与 agent_loop 的 usage 结算逻辑。
- 不做 DashScope 原生 chat 协议（仅文生图保留现状）。
- 不新增 vLLM / llama.cpp 独立 protocol（行为与 OpenAI 官方一致，由
  generic 覆盖；如后续需要独立 protocol 再加子类）。ark / deepseek /
  kimi / generic 四个新 protocol 字符串按 §3.3 初始范围决策创建。

## 8. 验收标准

1. 现有全部 openai_tests / bigmodel_tests / opencode_tests / aliyun_tests
   迁移后通过，行为无回归（尤其 usage 差分/累加、形态 A/B、cost 解析）。
2. 新增一个 OpenAI 兼容厂商 = 新增一个 profile 文件 + 工厂注册一行，
   不修改基类与既有子类（以 deepseek / kimi 的接入过程验证该论断）。
3. `create_llm_provider` 在仓库中仅存在一份（daemon 两处重复消除）。
4. 除 aliyun.rs 薄包装（§3.3 唯一例外）外，子类文件中不再出现
   `LlmProvider` trait 的委托实现样板。
5. 调研文档 §11 矩阵中每一行都能在某个 profile 中找到对应实现或"默认覆盖"
   的说明（文档与代码互为索引）。
