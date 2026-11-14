# 工作计划：wire × vendor 二维拆分（LLM protocol 字段重设计）

日期：2026-11-15
设计依据：`docs/design/2026-11-14-visp-design-wire-vendor-split.md`（已定稿）

## 概述

将 `LlmModelConfig.protocol` 承载的 wire（报文协议）与 vendor（厂商行为）
两个正交维度拆开：visp-config 新增 `wire` 枚举字段 + 厂商 wire 能力矩阵
（常量数据）+ 加载期校验；visp-llm 工厂按 wire 路由基类；visp-core
`ProviderMetadata` 新增 `wire` 字段（构造期赋值，openai 侧）。

范围边界（设计定稿决议）：Anthropic 侧 Profile 体系、aliyun、文生图 ×
wire、opencode-go + anthropic 均**不在本期**；`anthropic.rs` 零改动。

## 步骤 1：visp-config — Wire 枚举 + 能力矩阵 + 配置字段 + 加载期校验

### 1a：Wire 枚举与矩阵常量数据

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_wire_serde_accepts_known` | `"openai"`/`"anthropic"` 反序列化为对应枚举值，序列化回原字符串 |
| 2 | `test_wire_serde_rejects_unknown` | `"gemini"`/`"openai-responses"`/空串反序列化报错 |
| 3 | `test_default_wire` | `default_wire("anthropic") == Anthropic`；其余 9 个已知 protocol 均 `OpenAi` |
| 4 | `test_supported_wires` | kimi/deepseek/opencode/generic 返回含 Anthropic；bigmodel/ark/opencode-go/openai/anthropic 仅各自单 wire；未知 protocol 返回 None |
| 5 | `test_matrix_covers_registry_protocols` | 矩阵收录全部 10 个 protocol（aliyun 除外，见备注） |

#### 🟢 绿 — 实现
- `config.rs` 新增 `Wire` 枚举（`OpenAi`/`Anthropic`，serde 小写 rename，
  注释注明 `openai-responses`/`gemini` 为预留变体、本期不实现）。
- 新增矩阵常量数据 + 两个查询函数：`default_wire(protocol) -> Wire`
  （未知 protocol 返回 OpenAi 兜底）、`supported_wires(protocol) ->
  Option<&'static [Wire]>`（未知 protocol 返回 None）。
- 矩阵条目注释标注依据（kimi/deepseek/opencode/generic 的 anthropic
  支持依据调研文档、未经实测；opencode-go 仅 openai，Go 通道未实测）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-config && cargo clippy -p visp-config -- -D warnings
```
#### 📦 提交
`feat(visp-config): add Wire enum and vendor wire capability matrix`

### 1b：LlmModelConfig.wire 字段与 merge_override

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_wire_field_parses` | TOML 含 `wire = "anthropic"` 正确解析；缺省为 None |
| 2 | `test_wire_merge_override_some` | 项目级 `wire = "anthropic"` 覆盖全局 `wire = "openai"` |
| 3 | `test_wire_merge_override_none` | 项目级未写 wire 保持全局值 |
| 4 | `test_wire_merge_override_global_only` | 全局有、项目无 → 保持全局 |

#### 🟢 绿 — 实现
- `LlmModelConfig` 新增 `wire: Option<Wire>`（`#[serde(default)]`，
  config.rs:194-226 字段区）。
- `merge_override`（config.rs:255-288）按 Optional 模式补一行：
  `if override_.wire.is_some() { self.wire = override_.wire.clone(); }`。
- 测试写入 `tests_llmconfig`（config.rs:3457）/`tests_merge_build`
  （config.rs:3929）内联模块，沿用现有 helper 风格。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-config && cargo clippy -p visp-config -- -D warnings
```
#### 📦 提交
`feat(visp-config): add optional wire field to LlmModelConfig with merge support`

### 1c：加载期能力矩阵校验

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_matrix_pass_known_combos` | kimi+anthropic、deepseek+anthropic、generic+openai 等合法组合加载通过 |
| 2 | `test_matrix_rejects_anthropic_openai` | `protocol="anthropic"` + `wire="openai"` 加载报错，错误信息含合法取值 |
| 3 | `test_matrix_rejects_opencode_go_anthropic` | `protocol="opencode-go"` + `wire="anthropic"` 报错 |
| 4 | `test_matrix_skips_unknown_protocol` | 未知 protocol（如 `"foo"`）+ 显式 wire 不报错（保持现状 fail-late，由工厂报错） |
| 5 | `test_matrix_default_wire_never_rejected` | 全部 protocol 不写 wire 加载通过（存量配置回归） |

#### 🟢 绿 — 实现
- `load_config`（config.rs:856-930）解析成功后遍历 `llm.models`：
  仅当 `wire` 显式存在且 `supported_wires(protocol)` 为 Some 时校验
  组合；非法组合报错，错误信息含模型名、protocol、wire 及合法取值
  列表（如 `model 'x': protocol 'anthropic' does not support wire
  'openai' (supported: anthropic)`）。
- 未知 protocol 不在此层报错（与现状一致，工厂层 fail-late）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-config && cargo clippy -p visp-config -- -D warnings
```
#### 📦 提交
`feat(visp-config): validate protocol x wire capability matrix at load time`

## 步骤 2：visp-core — ProviderMetadata.wire 字段

### 2a：字段与向后兼容

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_metadata_wire_roundtrip` | 含 wire 的 metadata 序列化/反序列化一致 |
| 2 | `test_metadata_wire_backward_compat` | 不含 wire 字段的旧 JSON 反序列化成功，wire 为空串默认值 |

#### 🟢 绿 — 实现
- `ProviderMetadata`（provider_metadata.rs:6-36）新增
  `#[serde(default)] pub wire: String`。
- 测试写入现有 `provider_metadata_tests.rs`。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings
```
#### 📦 提交
`feat(visp-core): add wire field to ProviderMetadata with serde default`

## 步骤 3：visp-llm — 工厂路由 + metadata 挂载（串行，同 crate）

### 3a：wire 解析与基类路由

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_wire_resolution_default` | 不写 wire：anthropic → Anthropic 路径，kimi 等 → openai 路径 |
| 2 | `test_wire_resolution_explicit` | kimi + `wire=anthropic` → Anthropic 路径；kimi + `wire=openai` → openai 路径 |
| 3 | `test_anthropic_wire_requires_base_url` | kimi + anthropic wire 无 base_url → 报错信息指明需要 base_url |
| 4 | `test_anthropic_wire_constructs` | kimi + anthropic wire + base_url + api_key → 构造成功 |
| 5 | `test_existing_protocols_regression` | 全部 10 个 protocol 默认 wire 构造行为与改前一致（沿用 factory_tests.rs 现有用例 + 补充） |

#### 🟢 绿 — 实现
- `create_llm_provider`（factory.rs:50-67）：查注册表命中 protocol 后，
  解析最终 wire（`config.wire.unwrap_or(default_wire(protocol))`）；
  `wire == Anthropic` → 走 anthropic 构造路径（参照 build_anthropic
  factory.rs:141-148：require api_key（config 或 ANTHROPIC_API_KEY）、
  require_base_url、`AnthropicProvider::with_base_url/new`）；
  `wire == OpenAi` → 走原 protocol 的 builder。
- builder 签名扩展为 `fn(&LlmModelConfig, Wire)`（wire 透传给
  metadata 挂载，见 3b）；`build_anthropic` 忽略 wire 参数。
- `anthropic.rs` 零改动。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm && cargo clippy -p visp-llm -- -D warnings
```
#### 📦 提交
`feat(visp-llm): route provider base class by resolved wire`

### 3b：wire 透传至 ProviderMetadata（openai 侧）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_metadata_labels_contain_wire` | `metadata_labels()` 暴露 wire（或经由现有诊断路径验证） |
| 2 | `test_stream_metadata_carries_wire` | openai 流式收尾写入的 `ProviderMetadata.wire` 等于构造期传入的 wire |
| 3 | `test_wrapper_metadata_wire` | bigmodel/aliyun/opencode/opencode-go 薄包装透传 wire |

#### 🟢 绿 — 实现
- `OpenAiProvider::with_provider_metadata`（openai.rs:1324-1333）签名
  增加 `wire: Wire` 参数，存入 provider 状态（openai.rs:1285-1310 模式），
  流式收尾写入 metadata（openai.rs:1188-1191 模式）。
- 更新全部调用点：factory.rs 各 builder、bigmodel.rs:82-84、
  aliyun.rs:74-76、opencode.rs:156-158、opencode_go.rs:59-61（薄包装
  方法签名同步加 wire 参数）。
- `build_anthropic` 不挂 metadata（Anthropic 侧缺口随后续改造）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm && cargo clippy -p visp-llm -- -D warnings
```
#### 📦 提交
`feat(visp-llm): thread resolved wire into provider metadata`

### 3c：注册表 × 矩阵一致性测试

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `test_registry_protocols_in_matrix` | REGISTRY 每个 protocol 在 visp-config 矩阵中有条目（防两处数据漂移） |

#### 🟢 绿 — 实现
- `factory_tests.rs` 新增一致性测试（注册表 protocol 列表 vs
  `supported_wires` 返回 Some）。纯测试，无实现改动。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm
```
#### 📦 提交
`test(visp-llm): guard registry against wire matrix drift`

## Wave 并行策略

### Wave 1：数据层（2 个并行任务）
- 任务 A（visp-config）：1a → 1b → 1c（串行，同文件 config.rs）
- 任务 B（visp-core）：2a（独立 crate，无文件交集）

### Wave 2：工厂层（1 个任务，内部串行）
- 任务 C（visp-llm）：3a → 3b → 3c（3a/3b 均改 factory.rs，必须串行；
  依赖 Wave 1 的 Wire 枚举与 ProviderMetadata.wire）

### 收尾：全仓验证
```bash
cargo build --workspace --verbose
cargo clippy --workspace -- -D warnings
cargo fmt -- --check
cargo test --workspace --verbose
```

## 依赖关系总览

```
1a ─ 1b ─ 1c ──┐
               ├─→ 3a ─ 3b ─ 3c ─→ 全仓验证
2a ────────────┘
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|---|---|---|---|---|
| 1 | 2 | visp-config | 1a/1b/1c | 5 + 4 + 5 = 14 |
| 1 | 2 | visp-core | 2a | 2 |
| 2 | 1 | visp-llm | 3a/3b/3c | 5 + 3 + 1 = 9 |

## 备注

- **验证命令**：与 CI（.github/workflows/rust.yml）一致，每步跑
  `cargo test -p <crate> && cargo clippy -p <crate> -- -D warnings`。
- **visp-config 测试风格**：单文件内联模块（config.rs:3457 tests_llmconfig、
  3929 tests_merge_build），不建 tests/ 目录。
- **aliyun**：矩阵不收录（设计决议 2）；1a 测试用例 5 按"10 个 protocol
  减 aliyun"断言。
- **存量行为保持**：未知 protocol 仍 fail-late（工厂层 warn/报错），
  本设计不改；wire 校验仅针对显式配置的 wire。
- **Anthropic 侧 metadata**：`build_anthropic` 不挂 metadata（含 wire），
  缺口随 Anthropic provider 整体改造落地（设计 §3.4 注）。

## 已知限制与后续事项（TODO）

1. **Anthropic provider 整体改造**：Profile 体系（默认 base_url、
   extra_headers 对齐 D11 扩展点 8 签名、cost 提取）、provider_metadata
   挂载缺口、wire 字段挂载——统一在届时改造处理。
2. **opencode-go + anthropic**：Go 通道透传未实测；实测通过后在
   visp-config 矩阵加条目即可（常量数据，零代码改动）。
3. **文生图 × wire**：`image_generation` 模型的 wire 语义随文生图体系
   统一设计。
4. **`openai-responses` / `gemini` wire**：枚举预留，另行设计。
5. **存量 merge 遗漏（本次调研发现，非本设计引入）**：
   `merge_override`（config.rs:255-288）未合并 `use_tool` 与
   `image_generation`，项目级配置无法覆盖这两个字段——单独修复，
   不混入本设计提交。
