# visp 工作计划：Anthropic 兼容 Provider 基类-子类重构（厂商 Profile 体系）

日期：2026-11-15
设计依据：`docs/design/2026-11-15-visp-design-anthropic-compat-profiles.md`（已定稿，10 项反思问题全部定案）
参照实现：`crates/visp-llm/src/openai.rs` + `openai/profile.rs` + `openai/profiles/*`（OpenAI 侧对称体系）

## 概述

把 `anthropic.rs`（1337 行单体）重构为基类 + `AnthropicCompatProfile` 子类体系：
扩展点为 default_base_url / cache_marker_strategy / adjust_request_body / extra_headers；
基类统一流式 usage 解析、缓存字段解析（数值为主+对象明细）、错误信封双格式自适应、
provider_metadata 挂载。新增 ark/bigmodel 等 6 厂商 Profile，能力矩阵扩展，
工厂 match 分发。全程以 official 行为零变化为回归基线。

## 步骤 1：基础设施（Wave 1，2 个并行任务）

### 1a：visp-core UsageInfo 缓存 ttl 明细字段

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 旧 JSON 反序列化 | 不含明细字段的存量 UsageInfo JSON → 明细字段为 None（向后兼容） |
| 2 | 明细解析 | 含 `ephemeral_5m` / `ephemeral_1h` 数值的 JSON → 正确读入 |
| 3 | roundtrip | 含明细 → 序列化 → 反序列化，值不变 |
| 4 | None 序列化风格 | 明细为 None 时的序列化形态与现有 Option 字段风格一致（skip/null） |

#### 🟢 绿 — 实现
`visp-core` UsageInfo 新增两个 `Option<u64>` 明细字段（5m/1h），serde default；
不改动任何现有字段。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-core
```

#### 📦 提交
`feat(visp-core): UsageInfo 新增缓存 ttl 明细可选字段`

### 1b：visp-config 能力矩阵扩展

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | ark anthropic 合法 | `ark + wire=anthropic` 校验通过 |
| 2 | bigmodel anthropic 合法 | 同上 |
| 3 | 非法组合仍报错 | `openai + wire=anthropic` 等非法组合加载期报错（回归） |
| 4 | aliyun 不收录 | aliyun 行为不变 |
| 5 | 既有矩阵测试回归 | `validate_wire_matrix` 现有单测全绿 |

#### 🟢 绿 — 实现
`WIRE_MATRIX`（config.rs:220-235）：ark/bigmodel 增加 Anthropic；kimi/deepseek/
opencode/generic 条目注释更新为"依据调研文档（端点实测）"。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-config
```

#### 📦 提交
`feat(visp-config): 能力矩阵新增 ark/bigmodel anthropic wire`

## 步骤 2：基类重构（Wave 2，串行，后续一切的依赖）

### 2a：目录化 + Profile trait + 基类接线（official 行为零变化）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 现有 anthropic_tests 全绿 | 请求体（含 InMessages 缓存标记）、SSE、usage 口径、错误处理、重试、观测 span 均不变 |
| 2 | InMessages 基线 | official Profile 下 system 尾条 + tools 定义含 `{"type":"ephemeral"}`（=现状 anthropic.rs:85-106 行为） |
| 3 | trait 默认值 | default_base_url=None、strategy=InMessages、adjust/headers 恒等 |
| 4 | 构造接线 | new/with_base_url 接受 Profile；with_provider_metadata 可用 |

#### 🟢 绿 — 实现
- `anthropic.rs` 保持基类文件；新增 `anthropic/profile.rs`
  （`AnthropicCompatProfile` trait 四扩展点 + `CacheMarkerStrategy` 枚举
  {InMessages, TopLevelOnly, None} + 默认实现）、`anthropic/profiles/`
  （official.rs、generic.rs 空实现、mod re-export）。
- `AnthropicProvider` 增加 `profile: Arc<dyn AnthropicCompatProfile>` +
  protocol/provider/wire 字段（对齐 openai.rs:1288-1350 实际模式：Box 传入、
  Arc::from 持有、with_provider_metadata builder）。
- `build_anthropic_request`（anthropic.rs:16-119）cache_control 注入改为按
  `profile.cache_marker_strategy()` 分支；`anthropic-beta` 头等现状逻辑平移不动。
- `adjust_request_body` / `extra_headers` 接线进请求构建路径（默认空实现=现状）。
- `anthropic_tests.rs` 引用路径调整。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm
```

#### ♻️ 重构
无（本步即重构，official 行为以现有测试为回归证明）。

#### 📦 提交
`refactor(visp-llm): anthropic 基类接入 AnthropicCompatProfile 扩展点（official 行为不变）`

## 步骤 3：基类逻辑补齐 + 厂商 Profile（Wave 3，2 条并行 Lane）

### Lane A：基类逻辑（同文件串行 2b → 2c → 2d）

#### 3-A1（=2b）：缓存字段解析（数值为主 + 对象明细）

🔴 测试（anthropic_tests.rs）：
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 数值形态 | 官方样本：聚合取 `cache_creation_input_tokens`，明细 None |
| 2 | 对象形态 | Kimi 样本：聚合=数值字段（不与对象相加，官方两形态恒等场景不翻倍）；明细=5m/1h 存入 UsageInfo |
| 3 | 仅对象容错 | 数值缺失+对象存在（GLM 容错路径）：聚合=对象求和，明细有值 |
| 4 | 皆缺 | 聚合 0 + 明细 None |
| 5 | 流式口径回归 | message_start 快照 + message_delta 覆盖（累计口径）现有测试全绿 |
| 6 | 明细透传 | ChatEvent::UsageInfo 携带明细字段 |

🟢 实现：`update_anthropic_usage`（anthropic.rs:971-1002）+
`build_done_usage_info`（:1048-1057）改造；聚合语义与现状一致。
🧪 `cargo test -p visp-llm`
📦 `feat(visp-llm): anthropic 缓存字段数值为主+对象明细解析`

#### 3-A2（=2c）：错误信封双格式自适应

🔴 测试：
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | Anthropic 风格 | `{"type":"error","error":{...}}` → LlmError 正确分类+message |
| 2 | OpenAI 风格 | `{"error":{...}}` → 同上（Ark/Kimi/GLM） |
| 3 | Kimi 字符串变体 | `{"code":5,"error":"url.not_found",...}` → 不 panic、分类正确、信息不丢（body_text 兜底，不新增解析分支） |
| 4 | 非 JSON | body_text 透传（回归） |
| 5 | 状态码分类 | 429→RateLimit、401→Auth 不回退 |

🟢 实现：HTTP 错误分支（anthropic.rs:655-696）抽为独立解析函数，三段式自适应。
🧪 `cargo test -p visp-llm`
📦 `feat(visp-llm): anthropic 错误信封双格式自适应解析`

#### 3-A3（=2d）：provider_metadata 挂载补齐

🔴 测试：
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 三字段挂载 | (protocol, wire, provider) 正确出现在 OutputMetadata/UsageInfo.metadata（替换现状 anthropic.rs:930-953 硬编码） |
| 2 | 存量兼容 | 存量消息反序列化不受影响（wire serde default） |
| 3 | 回归 | 现有 metadata 相关测试全绿 |

🟢 实现：对齐 openai `with_provider_metadata` 路径，工厂传入三字段。
🧪 `cargo test -p visp-llm`
📦 `feat(visp-llm): anthropic 侧 provider_metadata 挂载补齐`

### Lane B：六厂商 Profile 文件（3a，仅新文件，不触碰 anthropic.rs）

#### 🔴 红 — 测试（新文件 anthropic/profile_tests.rs）
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | base_url 值 | ark/deepseek/kimi/bigmodel/opencode/official/generic 的 default_base_url 与设计 §4.3 表逐一相符（generic=None） |
| 2 | kimi TopLevelOnly | build_anthropic_request 产物：system/tools 无 cache_control、请求体顶层有 `{"type":"ephemeral"}` |
| 3 | deepseek None | 产物不含任何 cache_control |
| 4 | InMessages 三家 | ark/bigmodel/opencode：system 尾条 + tools 有标记（=official 基线） |
| 5 | adjust/headers 默认 | 各 Profile 恒等/空 |

#### 🟢 绿 — 实现
`anthropic/profiles/{ark,deepseek,kimi,bigmodel,opencode}.rs`：ZST 类型 +
仅声明差异（default_base_url + cache_marker_strategy），kimi 附注 5m 档默认、
bigmodel 附注未实证、opencode 附注会话头未实证（设计 §4.3 注记随代码注释落地）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm
```

#### 📦 提交
`feat(visp-llm): anthropic 六厂商 Profile（base_url + 缓存标记策略）`

## 步骤 4：工厂分发（Wave 4，串行）

### 4a：build_anthropic_with_wire match 分发 + base_url 解析

#### 🔴 红 — 测试（factory_tests.rs）
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 分发正确性 | 7 个 protocol → 正确 Profile 类型与默认 base_url |
| 2 | 显式覆盖 | 用户显式 base_url 优先于 Profile 默认 |
| 3 | generic 报错 | generic 未配置 base_url → 配置错误，文案指明显式配置 |
| 4 | 未知 protocol | 报错不回退 |
| 5 | 矩阵兜底扩展 | WIRE_MATRIX 声明 anthropic 的每个 protocol 均有分支（扩展 test_registry_protocols_in_matrix，factory_tests.rs:196-213） |
| 6 | 非法组合回归 | `openai + anthropic wire` 加载期报错 |

#### 🟢 绿 — 实现
`build_anthropic_with_wire`（factory.rs:167-190）：match 分发 Profile（与
build_ark 等同模式，不新建注册表结构）；base_url 解析"显式 > Profile 默认 >
报错"，移除 anthropic 分支的强制 require_base_url（factory.rs:85-92 仅保留
generic 无默认值时的报错语义）；`is_versioned_base_url` /v1/messages 拼接
保留（基类）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-llm && cargo test -p visp-config
```

#### 📦 提交
`feat(visp-llm): 工厂按 protocol 分发 anthropic Profile 与默认 base_url`

## 步骤 5：收尾（Wave 5，串行）

### 5a：全量验证 + 验收核对 + 已知限制记录

- `cargo test --workspace` 全绿 + `cargo clippy --workspace` 无新告警。
- 设计 §10 验收标准逐条核对（official 零变化 / 四厂商默认端点 / Kimi 顶层标记
  + 明细 / DeepSeek 无标记 / 双格式错误 / 字符串变体兜底 / metadata 挂载 /
  矩阵非法组合 / 矩阵-工厂兜底）。
- 已知限制写入 TODO 记录（docs）：bigmodel 缓存标记生效性未实证（实测后一行
  切换 TopLevelOnly）、opencode 会话头未实证（经 extra_headers 启用）、
  1h ttl 档位独立配置预留、GLM usage 容错路径待实测确认、adjust_request_body
  本期无已知用例。

📦 `docs: anthropic 兼容 Profile 实施收尾与已知限制记录`

## Wave 并行策略

### Wave 1：基础设施（2 个并行任务）
任务 A: 1a（visp-core）
任务 B: 1b（visp-config）

### Wave 2：基类重构（1 个任务，串行）
任务 A: 2a

### Wave 3：基类逻辑 + 厂商 Profile（2 条并行 Lane）
Lane A（anthropic.rs 串行）: 3-A1 → 3-A2 → 3-A3
Lane B（新文件）: 3a

### Wave 4：工厂分发（1 个任务，串行）
任务 A: 4a

### Wave 5：收尾（1 个任务）
任务 A: 5a

## 依赖关系总览

```
1a(visp-core) ──┐
                ├─→ 2a(trait+基类) ─→ Lane A: 2b→2c→2d ─┐
1b(visp-config)─┘         │                              ├─→ 4a(工厂) → 5a(收尾)
                          └────→ Lane B: 3a(profiles) ───┘
```

- 1a 独立于 1b；2a 依赖两者（明细字段被 2b 消费、矩阵被 4a 测试消费）。
- Lane A 与 Lane B 无文件写重叠（A 改 anthropic.rs + anthropic_tests.rs，
  B 仅新增 anthropic/profiles/* 与 anthropic/profile_tests.rs）。
- 4a 依赖 Lane A（metadata 传入）与 Lane B（Profile 类型存在）。

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | 2 | visp-core / visp-config | 1a, 1b | 4 + 5 |
| 2 | 1 | visp-llm | 2a | 4（含全量回归） |
| 3 | 2 lanes | visp-llm | 3-A1/A2/A3, 3a | 6 + 5 + 3 + 5 |
| 4 | 1 | visp-llm + visp-config | 4a | 6 |
| 5 | 1 | workspace | 5a | 全量 + 验收清单 |

## 备注

- **结构对称性**：设计 §3 树中的 `anthropic/mod.rs` 实际落地为
  `anthropic.rs`（基类文件）+ `anthropic/` 子目录（profile.rs、profiles/），
  与 OpenAI 侧实际结构一致（openai/ 下无 mod.rs，模块声明在 openai.rs:19-21）。
- **profile 持有**：基类用 `Arc<dyn AnthropicCompatProfile>`（openai.rs:1293
  实际模式；构造入参 Box、`Arc::from` 持有）。设计文档写 Box 指构造形态，两者不冲突。
- **测试命令**：`cargo test -p <crate>`；workspace 根为仓库根（crates/ 布局）。
- **回归基线**：2a 是唯一大规模移动代码的步骤，以"现有 anthropic_tests 全绿"
  为 official 零变化的证明；此后每步增量提交。
- **anthropic_tests.rs** 现以 `use super::*` 引用，目录化后路径调整集中在 2a。
- **不做事项**（设计 §9）：不实现 count_tokens、不解析 server_tool_use、
  不做模型名校验、不做 wire 运行时切换、OpenAI 侧零改动。
