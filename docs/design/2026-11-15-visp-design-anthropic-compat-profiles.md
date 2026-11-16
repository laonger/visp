# Anthropic 兼容 Provider 基类-子类设计（wire = anthropic 的厂商 Profile 体系）

日期：2026-11-15
前置设计：`2026-11-13-visp-design-openai-compat-profiles.md`（OpenAI 侧 Profile 体系）、
`2026-11-14-visp-design-wire-vendor-split.md`（wire × vendor 拆分，§3.3 预留本设计）
调研依据：`docs/learn/anthropic-compat-vendors.md`（下称"调研文档"）

## 1. 目标

一句话：把 `anthropic.rs` 单体实现重构为 **基类（Anthropic 通用实现）+
子类（厂商 Profile）** 的结构，与 OpenAI 侧 `OpenAiCompatProfile` 体系对称；
**缓存标记注入位置、厂商默认 base_url、错误信封解析、usage 缓存字段形态**
作为一等扩展点/基类统一逻辑，使 "任意厂商 × anthropic wire" 组合
（Kimi/DeepSeek/Ark/GLM 的 Anthropic 兼容端点）开箱即用，无需用户手填
base_url，也无需触碰基类解析代码。

详细描述：

- wire × vendor 拆分设计（2026-11-14）已落地工厂路由：`wire = "anthropic"`
  时构造 `AnthropicProvider`，但厂商行为即官方 Anthropic 默认，base_url
  必须由用户显式提供；能力矩阵中 kimi/deepseek/opencode/generic 声明支持
  anthropic，注释均为"依据调研文档、未经实测"。
- 调研文档已核实 8 个厂商的 anthropic 兼容端点、usage 行为、缓存字段
  差异与错误信封风格，是本次 Profile 划分的直接依据。
- 现状 `anthropic.rs`（约 1337 行）与重构前的 `openai.rs` 同构：请求构建、
  SSE 解析、usage 解析、错误解析、重试、观测全部内嵌，且未挂载
  provider_metadata（wire 拆分设计 §3.4 注明的已知缺口）。

## 2. 现状盘点

### 2.1 已有结构

| 位置 | 职责 | 问题 |
|---|---|---|
| `visp-llm/anthropic.rs` | Anthropic 兼容单体实现 | usage/缓存/错误逻辑内嵌；无 Profile 扩展点；无 provider_metadata 挂载 |
| `anthropic.rs:86-102` | cache_control 注入（system 尾条 + tools 定义） | 注入策略写死为官方协议形态；Kimi（仅顶层生效）、DeepSeek（忽略）无法适配 |
| `anthropic.rs:511-534` | `AnthropicProvider::new/with_base_url` | base_url 必须外部提供，厂商默认值缺失 |
| `anthropic.rs:971-1060` | usage 解析（>0 才更新 + saturating 差分） | 逻辑正确且与调研结论一致；ttl 明细对象未解析（本期补齐，供统计系统消费） |
| `factory.rs` | wire 路由 + `build_anthropic_with_wire` | vendor + anthropic wire 强制要求显式 base_url |
| `visp-config` `WIRE_MATRIX` | 能力矩阵常量 | ark/bigmodel 未声明 anthropic（调研已实测端点存在） |

### 2.2 与 OpenAI 侧的关键差异（决定扩展点取舍）

调研文档 §11 的核心结论：**anthropic wire 的流式 usage 形态在所有支持者
之间高度一致**（`message_start` 快照 + `message_delta` 覆盖，累计口径），
与 OpenAI wire 的"三种 usage 形态 + 两种累加语义"截然不同。因此：

- OpenAI 侧的 `extract_chunk_usage` / `usage_semantics` 两个核心扩展点，
  在 anthropic 侧**降级为基类固定逻辑**（形态统一，无厂商特判需求）；
- anthropic 侧真正的厂商差异集中在：**缓存标记注入位置**（请求侧）、
  **缓存字段形态**（响应侧）、**错误信封风格**、**默认 base_url**。

## 3. 模块划分

```
visp-llm/
├── anthropic/                       # 由单文件 anthropic.rs 升级为目录
│   ├── mod.rs                       # AnthropicProvider 基类：请求构建、SSE、重试、观测
│   ├── profile.rs                   # AnthropicCompatProfile trait（扩展点定义 + 默认实现）
│   └── profiles/                    # 子类：每个厂商一个文件
│       ├── official.rs              # 官方 Anthropic（= 现状行为）
│       ├── ark.rs                   # 火山方舟 /api/v3/messages（含 plan 网关）
│       ├── deepseek.rs              # DeepSeek /anthropic
│       ├── kimi.rs                  # 月之暗面 /anthropic
│       ├── bigmodel.rs              # 智谱 GLM /api/anthropic（国内 z.ai 同形态）
│       ├── opencode.rs              # opencode zen /zen/v1
│       └── generic.rs               # 未知网关兜底（vLLM 等自建端点）
├── anthropic_tests.rs               # 平移 + 新增（目录化后路径调整）
└── factory.rs                       # anthropic 侧路由挂 Profile
```

- 基类是唯一实现 `LlmProvider` 的地方；子类 = 一个实现
  `AnthropicCompatProfile` 的类型 + 一个构造函数，不写 trait 委托样板。
- 基类持有 `profile: Box<dyn AnthropicCompatProfile>`（与 OpenAI 侧 D1
  决策一致，对象安全 trait）。
- `OpenAiCompatProfile` 与 `AnthropicCompatProfile` 保持**两个独立 trait**
  （wire 拆分设计 §3.3 既定原则）：双协议厂商（kimi/deepseek/opencode/
  generic）各自实现两个 Profile；单协议厂商只实现其一。

## 4. 扩展点详细设计

### 4.1 基类固定逻辑（不设扩展点，与 OpenAI 侧的取舍差异）

1. **流式 usage 解析**：`message_start.message.usage` 初始化快照 +
   `message_delta.usage` 覆盖（累计口径，不累加）。现状
   `update_anthropic_usage` 的">0 才更新"容错实现保留（对缺失字段
   稳健），平移进基类。依据：调研文档 §11.2，所有支持者形态一致。
2. **缓存字段解析**（基类统一，数值为主、对象为明细；调研样本核实：
   所有有文档/源码依据的厂商——官方/Kimi/DeepSeek/vLLM——数值字段
   `cache_creation_input_tokens` / `cache_read_input_tokens` 均存在，
   对象形态 `cache_creation.ephemeral_5m/1h` 是补充明细）：
   - **聚合值**：数值字段优先；数值缺失且对象存在 → 对象求和兜底
     （覆盖 GLM 等未公开形态厂商的容错路径）；皆缺 → 0。聚合语义
     与现状一致，不与对象相加（官方两形态恒等，相加即翻倍）。
   - **明细值**（本期新增，不参与聚合）：对象存在 → 解析
     `ephemeral_5m_input_tokens` / `ephemeral_1h_input_tokens` 存入
     `UsageInfo` 新增可选明细字段；对象缺失（数值形态厂商）→ None。
     Kimi 明细必返 → 恒有值。
   - **落点**：`visp-core` `UsageInfo` 新增可选明细字段（serde
     default，向后兼容，存量消息反序列化不受影响）——对 wire 拆分
     设计"visp-core 无改动"的一处增补。后续统计系统接入时直接消费
     明细字段，无需再改解析层。
3. **错误信封解析**（基类双格式自适应）：先按 Anthropic 风格
   （`{"type":"error","error":{...}}`）解析，未命中则按 OpenAI 风格
   （`{"error":{...}}`）解析，两者都未命中回退现状的 body_text 透传。
   依据：调研文档 §11.5，两种风格与 wire 无关（Anthropic 风格：
   官方/DeepSeek/zen/vLLM；OpenAI 风格：Ark/Kimi/GLM），基类自适应
   使 generic 网关无需预知风格；不做 Profile 扩展点（YAGNI，实测发现
   第三种风格再升级）。
4. **重试**：与 OpenAI 侧同原则（见 OpenAI 侧设计文档 2026-11-13
   重试决策）——现状各厂商无 anthropic wire
   重试差异实证，保持基类固定实现，不暴露扩展点。
5. **cost**：调研未发现任何厂商在 anthropic wire 上报 cost 字段
   （opencode zen 的 cost 在 OpenAI wire 帧顶层，anthropic wire 透传
   上游无 cost 实证）。`UsageInfo.cost` 恒 None，不设扩展点；实测发现
   后再加（OpenAI 侧 `extract_cost` 的独立函数模式可平移复用）。
6. **count_tokens**：现状代码无调用方，不实现（DeepSeek/vLLM 有端点、
   Kimi 无，差异存在但无消费方；YAGNI）。

### 4.2 扩展点 trait `AnthropicCompatProfile`（anthropic/profile.rs）

围绕调研发现的厂商差异定义四个扩展点，全部有默认实现
（默认 = 官方 Anthropic 行为）：

1. **默认 base_url** `default_base_url() -> Option<&'static str>`：
   - official：`https://api.anthropic.com`
   - ark：`https://ark.cn-beijing.volces.com/api/v3`
   - deepseek：`https://api.deepseek.com/anthropic`
   - kimi：`https://api.moonshot.cn/anthropic`
   - bigmodel：`https://open.bigmodel.cn/api/anthropic`
   - opencode：`https://opencode.ai/zen/v1`
   - generic：`None`（vLLM 等自建端点地址因部署而异，必须显式配置）
   **语义**：显式配置优先，Profile 默认值兜底——放宽现状"vendor +
   anthropic wire 必须显式 base_url"的强制约束（向后兼容的放宽：
   存量显式配置行为不变，未配置者从报错变为使用官方调研核实的端点）。
   现状 `is_versioned_base_url` 的 `/v1/messages` 拼接规则保留（基类）。
2. **缓存标记注入策略** `cache_marker_strategy() -> CacheMarkerStrategy`：
   请求侧 cache_control 的注入位置，替换现状 `anthropic.rs:86-102`
   的写死逻辑：
   - `InMessages`（默认）：system 尾条 + tools 定义注入 `cache_control`
     （官方协议、Ark、bigmodel、opencode、generic）；
   - `TopLevelOnly`：仅在请求体顶层注入 `cache_control`
     （Kimi：消息体内的标记被忽略，调研文档 §8）；
   - `None`：不注入任何缓存标记（DeepSeek：`cache_control` 被忽略，
     缓存全自动，发送无意义）。
   标记**取值**统一为官方协议形态 `{"type":"ephemeral"}`（无 ttl），
   策略只决定位置不决定取值；Kimi 端无 ttl 时默认按 5m 档读写缓存
   （调研文档 §8）。1h 档位等 visp 有 ttl 配置需求时以独立配置引入，
   不与位置策略耦合。
3. **请求体修正** `adjust_request_body(body)`：与 OpenAI 侧扩展点 7
   同语义（厂商强制修正，extra/用户参数透传之后执行）。本期无已知
   用例——已知厂商差异均无需请求体修正：visp 现状固定发送
   `{"type":"enabled","budget_tokens":N}`（`anthropic.rs:45-71`），
   DeepSeek 对该形态直接接受（`budget_tokens` 被忽略）；
   `top_k`/`container`/`mcp_servers` 被忽略的厂商不影响请求合法性。
   仅预留 trait 方法，默认空实现。
4. **额外请求头** `extra_headers(config: &LlmConfig)`：与 OpenAI 侧
   扩展点 8 同语义（每请求构建时调用，per-session 值由此获取）。
   本期无已实证用例，仅预留，默认空。

### 4.3 各 Profile 声明汇总

| Profile | default_base_url | cache_marker_strategy | adjust/headers | 依据 |
|---|---|---|---|---|
| official | api.anthropic.com | InMessages | 默认 | 现状行为 |
| ark | …/api/v3 | InMessages | 默认 | 调研 §2（端点实测 401；usage 行为用量调研 §2.3） |
| deepseek | …/anthropic | None | 默认 | 调研 §6（cache_control 忽略、cache_creation 恒 0） |
| kimi | …/anthropic | TopLevelOnly | 默认 | 调研 §8（顶层 cache_control、对象形态明细恒返） |
| bigmodel | …/api/anthropic | InMessages（缓存标记生效性未实证；实测若被忽略，改 TopLevelOnly 为一行变更） | 默认 | 调研 §7（端点实测 401；usage 字段未公开，按基类容错路径） |
| opencode | …/zen/v1 | InMessages | 默认（会话头需求未实证，实测确认后经 extra_headers 启用） | 调研 §4（透传上游） |
| generic | None | InMessages | 默认 | vLLM 等自建端点（调研 §9） |

### 4.4 provider_metadata 挂载补齐

随本次改造落地 wire 拆分设计 §3.4 注明的已知缺口：基类对齐 OpenAI 侧
`with_provider_metadata` 路径，工厂在构造时传入
(protocol, wire, provider)，响应处理时透传写入 metadata。存量消息
反序列化兼容（wire 字段 serde default 已在 visp-core 落地）。

## 5. 能力矩阵更新（visp-config）

依据调研文档实测结论扩展 `WIRE_MATRIX`：

- `ark`：`[OpenAi, Anthropic]`（端点实测存在）；
- `bigmodel`：`[OpenAi, Anthropic]`（端点实测存在）；
- kimi/deepseek/opencode/generic 的既有 anthropic 条目注释更新为
  "依据 `docs/learn/anthropic-compat-vendors.md`（端点实测）"；
- `opencode-go`、`openai`、`anthropic` 行不变；
- `aliyun` 仍不收录（wire 拆分设计既定）。

工厂 Profile 分发与矩阵的一致性兜底测试随新增条目扩展。

## 6. 工厂改动

`build_anthropic_with_wire` 构造流程调整为：

1. 按 protocol 在 `build_anthropic_with_wire` 内 match 分发选择
   Profile（变化量，与 OpenAI 侧 build_* 模式同文件同模式）；
2. base_url 解析：用户显式配置优先，否则 Profile `default_base_url`，
   两者皆无（generic 未配置）→ 配置错误，报错信息指明需显式配置；
3. 构造 `AnthropicProvider`（基类）+ 挂 Profile + 传 provider_metadata。

## 7. 依赖关系

- `visp-llm/anthropic/` 新目录：profile.rs 依赖 visp-core（LlmConfig、
  LlmError）与 serde_json；profiles/* 依赖 profile.rs；mod.rs 依赖
  profile.rs + streaming.rs + util.rs。
- `factory.rs`：`build_anthropic_with_wire` 内按 protocol match 分发
  Profile（与 OpenAI 侧 build_* 模式一致，不新建注册表结构）。
- `visp-config`：仅 WIRE_MATRIX 常量数据扩展。
- `visp-core`：一处增补——`UsageInfo` 新增缓存 ttl 明细可选字段
  （serde default，向后兼容）；其余无改动（ProviderMetadata.wire
  已落地）。
- OpenAI 侧（openai/*）零改动。

## 8. 核心数据流

配置加载 → wire 枚举 + 能力矩阵校验（visp-config）→ 工厂按 protocol
查 Profile 分发 → 解析最终 wire → wire = anthropic 时：
`build_anthropic_with_wire` 内 match 分发 Profile → 解析 base_url
（显式 > Profile 默认 > 报错）→ 构造基类 + 挂
Profile + metadata → 请求构建（Profile 决定 cache 标记注入位置与
extra_headers）→ SSE 解析（基类统一：message_start 快照 + message_delta
覆盖 + 缓存字段数值为主、对象明细保留）→ 错误路径（基类双格式自适应）→
UsageInfo/UsageDelta 发射（口径与现状一致）。

## 9. 不做什么

- 不实现 `openai-responses` / `gemini` wire（既定预留）。
- 不统一 `OpenAiCompatProfile` 与 `AnthropicCompatProfile` 为单一 trait。
- 不改动 OpenAI 侧 Profile 体系任何语义。
- 不实现 count_tokens 调用（现状无消费方）。
- 不为 GLM anthropic wire 的 usage 字段做厂商特判（官方未公开，走基类
  容错路径；实测确认后再决定是否需要 Profile 扩展点）。
- 不做配置层模型名与 vendor 匹配校验（调研 §11.7：DeepSeek 接受
  `claude*` 名，其余厂商要求自家模型名）。配错模型名由上游 400 自然
  暴露，错误信封经双格式解析后含厂商 message + request_id，可读性
  足够。理由：模型名清单随厂商迭代频繁变化，维护成本高且前缀规则有
  误伤风险（如 DeepSeek 接受 `claude*` 特例无法用简单规则表达）；
  与 OpenAI 侧现状一致（两侧对称）。
- 不解析 usage.server_tool_use（DeepSeek web search 计数，调研 §6：
  visp 不发 web_search 工具，无消费方；serde_json 忽略未知键天然
  不报错）。后续统计系统若需要，随 UsageInfo 明细字段扩展一并引入
  （与缓存 ttl 明细同一扩展路径）。
- 不做 wire 级别运行时切换（wire 是构造期属性）。
- 不迁移存量配置、不改 `protocol` 字段语义。

## 10. 验收标准

- 存量 anthropic 配置（official Profile）行为与重构前完全一致：
  请求体（含 InMessages 缓存标记）、SSE 解析、usage 口径、错误处理、
  重试、观测 span 均不变。
- `kimi`/`deepseek`/`ark`/`bigmodel` + `wire = "anthropic"` 组合：
  不配 base_url 时使用调研核实的默认端点；显式配置覆盖默认值。
- Kimi anthropic wire：缓存标记仅出现在请求体顶层；usage 聚合值取
  数值字段 `cache_creation_input_tokens`（不与对象相加）；ttl 明细
  `cache_creation.ephemeral_5m/1h` 解析存入 `UsageInfo` 明细字段。
- DeepSeek anthropic wire：请求不含任何 cache_control 标记；
  cache_creation 恒 0、cache_read 正确上报；明细字段为 None。
- 错误信封：Anthropic 风格与 OpenAI 风格响应均能解析为对应 LlmError
  （RateLimit/Auth/Api 分类不回退）。
- Kimi 字符串 error 变体（`{"code":5,"error":"url.not_found",...}`，
  调研 404 探测实测形态）：不 panic、错误分类正确、信息不丢失
  （走 body_text 兜底，不新增解析分支）。
- provider_metadata (protocol, wire, provider) 在 anthropic 侧正确挂载。
- 能力矩阵新增 ark/bigmodel anthropic 条目后，非法组合（如
  `openai + anthropic wire`）仍在加载期报错。
- 工厂与矩阵一致性兜底测试通过：WIRE_MATRIX 中声明 anthropic wire 的
  每个 protocol 在 `build_anthropic_with_wire` 中均有 Profile 分支，
  未知 protocol 报错不回退。
