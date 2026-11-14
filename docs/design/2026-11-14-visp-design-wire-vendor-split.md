# wire × vendor 二维拆分：LLM protocol 字段重设计

日期：2026-11-14
前置设计：`2026-11-13-visp-design-openai-compat-profiles.md`（下称"Profile 设计"）
调研依据：`docs/learn/llm-usage-reporting-vendors.md`

## 1. 目标

一句话：把 `LlmModelConfig.protocol` 单字段承载的两个正交维度拆开——
**wire（报文协议：OpenAI Chat / Anthropic Messages / 未来 Responses、Gemini）**
与 **vendor（厂商行为 Profile：kimi / deepseek / ark / bigmodel / opencode /
generic）**——使任意厂商可搭配任意其支持的报文协议，且存量配置零破坏。

### 问题陈述

现状 `protocol` 同时编码两个维度，工厂注册表是 `protocol → provider 构造`
的扁平映射。导致：

- 无法表达 "anthropic 报文 + kimi 厂商行为"（Kimi Anthropic 兼容端点、
  DeepSeek Anthropic 兼容端点、opencode zen 三协议、Command Code 三端点
  均是现实需求，见调研文档 §4/§5）。
- `protocol = "anthropic"` 时厂商行为退化为官方 Anthropic 默认；
  `protocol = "kimi"` 时锁死 OpenAI 报文。
- 未来接入 Responses API / Gemini 协议时，protocol 字符串组合爆炸
  （`kimi-responses` / `opencode-gemini` …）。

### 设计原则

- **加法不改法**：存量 `protocol` 字符串语义不变（仍是厂商注册键 + 默认
  wire），新增可选字段覆盖 wire。用户现有 daemon.toml 不需要任何修改。
- **Profile 设计的延续**：OpenAI 兼容侧的 `OpenAiCompatProfile` 体系不动；
  本设计只解决 "profile 挂到哪个基类上" 的路由问题。

## 2. 模块划分

| 模块 | 改动 |
|---|---|
| `visp-config` | `LlmModelConfig` 新增 wire 枚举字段；**能力矩阵常量数据**与加载期校验（未知 wire、非法 protocol × wire 组合报错） |
| `visp-llm/factory.rs` | 注册表从 `protocol → builder` 变为 `protocol → (默认 wire, profile 构造)`；wire 决定基类路由 |
| `visp-llm/openai/*` | 不改动（OpenAI 兼容 Profile 体系原样） |
| `visp-llm/anthropic.rs` | 不改动（Anthropic Profile 体系随后续整体改造） |
| `visp-core/provider_metadata.rs` | `ProviderMetadata` 新增 `wire` 字段（D14 延伸，见 §3.3） |

## 3. 详细设计

### 3.1 配置语义：protocol 保持厂商语义，wire 新增报文语义

- `protocol`：含义收窄为 **厂商注册键**（取值集合不变：openai / anthropic /
  bigmodel / opencode / opencode-go / aliyun / ark / deepseek / kimi /
  generic）。每个 protocol 声明一个 **默认 wire**（现有全部厂商默认
  openai，`anthropic` 默认 anthropic）。
- 新增可选字段 `wire`：显式覆盖报文协议，取值 `openai` / `anthropic`
  （枚举预留 `openai-responses` / `gemini`，本期不实现）。
  - **默认值**：wire 缺省时默认为 `openai`。
  - **例外**：`protocol = "anthropic"` 的默认 wire 为 `anthropic`
    （该厂商不支持 openai 报文，见能力矩阵；否则存量 anthropic 配置
    会被默认值破坏）。
  - **配置合并**：`merge_override` 中 wire 按 Optional 字段处理——
    项目级写了就覆盖，没写保持全局值（与其他 Optional 字段一致）。
- 语义组合规则：
  - `wire` 缺省 → 使用 protocol 的默认 wire（存量配置行为完全不变）。
  - `protocol = "kimi"` + `wire = "anthropic"` → Kimi 厂商行为 + Anthropic
    Messages 报文（base_url 需用户指向 Kimi 的 anthropic 端点）。
  - `protocol = "anthropic"` + `wire = "anthropic"` → 与现状等价（官方
    Anthropic，无厂商差异）。
  - `protocol = "anthropic"` + `wire = "openai"` → **配置错误**（anthropic
    厂商不支持 openai 报文；见能力矩阵，见下）。
  - 未知 wire 值 → 配置加载报错（fail-fast，与未知 protocol 同等处理）。
- **校验两层，各归其位**：
  - **wire 枚举值合法性**：wire 在 visp-config 中定义为枚举（serde 反
    序列化拒绝未知值），配置加载时报错。
  - **能力矩阵 (protocol × wire)**：作为**常量数据**维护在 visp-config
    中（厂商支持哪些报文协议是稳定事实，属于常量），配置加载时校验
    组合合法性。工厂注册表（visp-llm）是**变化量**（构造逻辑、Profile
    实现），不重复声明能力。两处数据的一致性由工厂测试兜底：注册表
    中的每个 protocol 必须出现在 config 侧矩阵中。
- **厂商 wire 能力矩阵**：初始矩阵：openai 系厂商（bigmodel/opencode/
  ark/deepseek/kimi/generic）支持 openai；kimi/deepseek/opencode/
  generic 额外声明支持 anthropic；anthropic 厂商仅支持 anthropic。
  opencode-go 仅声明支持 openai（Go 通道对 anthropic 上游的透传未
  实测，暂不开放，实测通过后加矩阵条目即可）。
  未实测的厂商+wire 组合在矩阵条目注明 "依据调研文档、未经实测"。
- **aliyun 不在本设计范围内**：aliyun 为 DashScope 原生文生图薄包装，
  不走 chat wire，其 wire 语义另行处理；矩阵不收录 aliyun 条目。
- **文生图与 wire 的组合校验暂不处理**：`image_generation` 模型的
  wire 语义随文生图体系后续统一设计；本设计的能力矩阵仅覆盖 chat
  模型。

### 3.2 工厂路由：wire 决定基类，vendor 决定行为

工厂注册表保持 "protocol → 构造函数"（变化量，不重复声明能力）；
wire 解析所需的默认 wire 与支持 wire 集合由 visp-config 矩阵常量
提供（单一来源）。构造流程：

1. 解析 wire（显式配置优先，否则默认）；
2. 校验 (protocol, wire) 在能力矩阵内，否则配置错误；
3. 按 wire 选择基类：openai → `OpenAiProvider`（挂 `OpenAiCompatProfile`，
   现状体系）；anthropic → `AnthropicProvider`（厂商行为即官方 Anthropic
   默认，Profile 体系随后续改造，见 §3.3）；
4. 厂商默认 base_url：openai 侧由 Profile 声明（现状）；anthropic 侧
   本期无 Profile，base_url 由用户配置显式提供。

### 3.3 Anthropic 侧：本设计仅预留路由位，Profile 体系后续统一处理

现状 `AnthropicProvider` 无 Profile 体系。**本设计不新增 Anthropic 侧
Profile**——Anthropic provider 后续将整体改造（含 provider_metadata
挂载缺口，见 §3.4 注），薄 Profile 的扩展点设计（默认 base_url、
额外请求头、cost 提取等）随届时改造统一处理。

本设计在 Anthropic 侧只做一件事：**工厂路由**——`wire = "anthropic"`
时构造 `AnthropicProvider`，厂商行为即官方 Anthropic 默认（base_url
由用户配置提供，openai 系厂商的 anthropic 兼容端点需用户显式指定）。
厂商级差异（如 kimi anthropic 端点的特殊行为）若实测发现，随 Anthropic
改造一并扩展。

`OpenAiCompatProfile` 与未来的 Anthropic Profile 是 **两个独立 trait**，
厂商可只实现其一（只支持一种 wire 的厂商）或都实现（双协议厂商）。
不做统一 trait——两 wire 的扩展点集合差异太大，强行统一会迫使
OpenAI 侧 Profile 携带大量无意义默认实现。

### 3.4 观测元数据（D14 延伸）

`ProviderMetadata` 新增 `wire: String` 字段（`#[serde(default)]` 兼容
存量消息），取值为实际使用的 wire。**赋值路径**：wire 是构造期属性，
在工厂解析出最终 wire 后，与 protocol/provider 同路径传入 provider
构造（openai 侧走现有 `with_provider_metadata`），响应处理时透传
写入 metadata，不做响应期推断。`protocol` 字段语义不变（厂商注册
键），按厂商统计用量的现有路径不受影响；wire 字段支持未来按报文协议
维度统计（如排查某厂商 anthropic 端点的用量口径差异）。

> 注：现状 anthropic 侧未挂载 provider_metadata（已知缺口）。Anthropic
> provider 后续将整体改造，本设计不处理该缺口，wire 字段的挂载随届时
> 改造一并落地。

## 4. 核心数据流

配置加载 → wire 枚举值校验 + 能力矩阵校验（visp-config 常量数据，
非法组合加载期报错）→ 工厂按 protocol 查注册表 → 解析最终 wire →
按 wire 选基类 + 挂对应侧 Profile → 构造 provider → 请求/响应按
wire 的报文规范处理 → ProviderMetadata 记录 (protocol, wire, provider)。

## 5. 依赖关系

- visp-config 依赖不变；新增字段为纯加法。
- visp-llm：factory 新增 anthropic 侧路由；anthropic.rs 零改动；openai
  体系零改动。
- visp-core：ProviderMetadata 加字段（serde default，向后兼容）。

## 6. 不做什么

- 不实现 `openai-responses` / `gemini` wire（枚举预留，另行设计）。
- 不重命名 `protocol` 字段、不迁移存量配置（加法原则）。
- 不为 Anthropic 侧新增 Profile 体系（默认 base_url / 额外请求头 /
  cost 提取等扩展点随 Anthropic provider 后续整体改造统一设计）。
- 不改动 OpenAI 兼容 Profile 体系的任何扩展点语义。
- 不做 wire 级别的运行时切换（wire 是构造期属性，随 provider 实例固定）。

## 7. 验收标准

- 存量 daemon.toml（全部现有 protocol 用法）加载行为与重构前一致，
  ProviderMetadata 反序列化兼容旧消息。
- `kimi + anthropic wire`、`deepseek + anthropic wire` 组合可配置、可
  构造、usage 按 Anthropic 报文口径正确上报（实测项）。
- `anthropic + openai wire`、未知 wire 值在配置加载时报错且报错信息
  指明合法取值。
- 项目级 daemon.toml 覆盖 wire 生效（写了覆盖、没写保持全局）。
- 工厂注册表单一来源：新增厂商 = 注册表一行 + OpenAI 侧 Profile 实现
  （Anthropic 侧 Profile 随后续改造）。
