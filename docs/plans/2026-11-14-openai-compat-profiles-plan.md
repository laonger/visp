# 工作计划：OpenAI 兼容 Provider 基类-子类重构

日期：2026-11-14
设计依据：`docs/design/2026-11-13-visp-design-openai-compat-profiles.md`（下称"设计文档"）

## 概述

将 `openai.rs` 单体重构为 `openai/` 基类模块 + 8 个厂商 Profile，收敛工厂到
visp-llm，ProviderMetadata 增 protocol/provider。全程保持行为无回归
（现有 4 组测试迁移后全绿）。

## 步骤 1：基础类型与 trait（Wave 1，3 个并行任务）

### 1a. `openai/usage.rs` — RawUsage + UsageAccumulator

从 openai.rs 抽出与厂商无关的累加逻辑（设计 D2/D5/D6）。

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | Cumulative 差分：running-total 流逐块差分，最终值收敛于末块快照 |
| 2 | Cumulative 中间块缺 usage：相邻 seen 差值正确 |
| 3 | Delta 直加：opencode 形态逐块累加 |
| 4 | cost 单值：取最后一次非 None 覆盖 |
| 5 | 字段缺失填 0（D6） |
| 6 | input/cache 口径不变量：input 不叠加 cache（B1） |

#### 🟢 绿 — 实现

RawUsage 五归一化字段（input/output/cache_read/cache_creation/cost）+
`raw_usage: Value` 原始透传；UsageAccumulator 按 `usage_semantics` 分支
（Cumulative 差分 / Delta 直加）。

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm usage
```

#### ♻️ 重构

无（新文件）。

#### 📦 提交

```
feat(llm): extract RawUsage + UsageAccumulator from openai.rs
```

### 1b. `openai/profile.rs` — OpenAiCompatProfile trait

10 个扩展点 + 默认实现（默认 = OpenAI 官方行为，设计 D7-D11）。

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | 默认 extract 兼容形态 A（choices:[] 独立块）与形态 B（尾 chunk 挂 usage） |
| 2 | 提取阶段 cache 恒 0，raw_usage 原样透传 |
| 3 | 默认 extract_cost：帧顶层优先 → usage 内 → None |
| 4 | 默认 map_cache_fields：prompt_tokens_details.cached_tokens → cache_read |
| 5 | 默认 usage_request_options=StreamOptions / semantics=Cumulative / echo=Passthrough |
| 6 | 默认 extra_headers 返回空、adjust_request_body 恒等 |

#### 🟢 绿 — 实现

trait 定义 + 全部默认方法；不依赖基类，可独立编译测试。

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm profile
```

#### 📦 提交

```
feat(llm): add OpenAiCompatProfile trait with default impls
```

### 1c. ProviderMetadata 扩展（visp-core，设计 D14）

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | 序列化含 protocol/provider 两字段 |
| 2 | 旧 JSON（无字段）反序列化为空串（serde default） |
| 3 | anthropic 路径填写正确 |

#### 🟢 绿 — 实现

visp-core/provider_metadata.rs 加 `#[serde(default)]` 字段；anthropic.rs 填写。

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core provider_metadata
```

#### 📦 提交

```
feat(core): add protocol/provider to ProviderMetadata
```

## 步骤 2：基类改造 + 工厂收敛（Wave 2，串行）

### 2a. `openai/mod.rs` 基类改造 + openai_official/generic 子类

openai.rs → openai/ 目录；基类持有 `profile: Box<dyn OpenAiCompatProfile>`，
扩展点接入请求构建（extra 透传先、adjust 后，D15）、SSE 解析、usage 管线；
删除 `UsageMode` / extra 键解析；`{session}` 占位符删除（extra_headers(config)
请求时调用）；重试保持基类固定（D16）。openai_tests.rs（102 个）迁移到新路径。
openai_official.rs（全默认）与 generic.rs（同 openai_official）随本步创建。

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | 迁移后 openai 现有测试全绿（回归） |
| 2 | adjust 在 extra 透传之后生效，键冲突厂商赢（D15） |
| 3 | extra_headers(config) per-session 解析；session_id 缺失跳过该头 |

#### 🟢 绿 — 实现

基类管线接入 Profile 扩展点；子类不再写 LlmProvider 委托样板。

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm
```

#### 📦 提交

```
refactor(llm): openai.rs → base class + profile hooks
```

### 2b. `factory.rs` + daemon 收敛

唯一 `create_llm_provider(&LlmModelConfig)`；注册表
`protocol → fn(&LlmModelConfig) -> Box<dyn Profile>`；daemon main.rs:61 /
service.rs:97 两处重复消除。

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | 每个 protocol 字符串（openai/bigmodel/opencode/opencode-go/aliyun/ark/deepseek/kimi/generic）解析到正确 provider 类型 |
| 2 | 未知 protocol 报错 |

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm -p visp-daemon factory
```

#### 📦 提交

```
refactor(llm): single provider factory, dedupe daemon
```

### 2c. 基类填写 ProviderMetadata

构造时从 LlmModelConfig 捕获 protocol/provider（provider 缺省回落
protocol），响应完成时写入。

#### 🔴 红 — 测试

| # | 测试用例 |
|---|---|
| 1 | 流式完成后 metadata 含两字段 |
| 2 | provider=None 时回落 protocol |

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm -p visp-core
```

#### 📦 提交

```
feat(llm): record protocol/provider in provider metadata
```

## 步骤 3：子类全建（Wave 3，6 个并行任务）

每个子类 = Profile 实现 + 构造函数 + 专属测试；未实测厂商
（ark/deepseek/kimi/generic）文件头标注。

| 任务 | 文件 | 差异点 | 关键测试 |
|---|---|---|---|
| 3a | ark.rs | ChunkIncludeUsage | 逐 chunk 快照 + Cumulative 差分收敛；请求体含 chunk_include_usage |
| 3b | dashscope.rs + aliyun 薄包装 | 全默认 | aliyun_tests 迁移；文生图路径不回归 |
| 3c | opencode.rs（吸收 opencode_go.rs） | None/Delta/FillMissing/extract_cost 重写/extra_headers(config)/双 protocol 默认 base_url | opencode_tests + opencode_go_tests 迁移；cost 字符串解析；session 缺失跳过头；两 protocol 端点选择 |
| 3d | deepseek.rs | map_cache_fields（hit/miss） | prompt_cache_hit_tokens → cache_read；cached_tokens 别名 |
| 3e | bigmodel.rs | None + temperature clamp [0,1] | bigmodel_tests 迁移；clamp 生效且 extra 不冲突（D15） |
| 3f | kimi.rs | map_cache_fields（cache_write） | cache_write_tokens → cache_creation |

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-llm
```

#### 📦 提交

每任务一个 commit：`feat(llm): add <vendor> profile`

## 步骤 4：验收与收尾（Wave 4，3 个并行任务）

- **4a** 验收清单执行（设计 §8 五条：测试全绿 / 新增厂商论断 / 工厂唯一 /
  无委托样板 / 矩阵互为索引）
- **4b** TODO 文档：opencode.allowance 未实现（TODO(visp) 已留）、
  Snapshot 变体预留、ark/deepseek/kimi/generic 未实测
- **4c** 全量 `cargo test --workspace` + clippy

## Wave 并行策略

```
Wave 1（3 并行）: 1a ─┐
                  1b ─┼→ Wave 2（串行）: 2a → 2b → 2c
                  1c ─┘         │
                                ↓
Wave 3（6 并行）: 3a 3b 3c 3d 3e 3f
                                ↓
Wave 4（3 并行）: 4a 4b 4c
```

## 依赖关系总览

- 1a/1b/1c 互不依赖，可并行；1b 的 trait 是 2a 与全部 Wave 3 的前置
- 2a 依赖 1a + 1b；2b 依赖 2a；2c 依赖 2a + 1c
- Wave 3 各任务只依赖 2a（trait + 基类），互不依赖，可并行
- Wave 4 依赖全部前置

## 测试覆盖汇总

| Wave | 并行数 | 模块 | 测试量 |
|---|---|---|---|
| 1 | 3 | visp-llm(usage/profile) + visp-core | ~15 新增 |
| 2 | 串行 | visp-llm(openai/factory) + visp-daemon | 102 迁移 + ~8 新增 |
| 3 | 6 | visp-llm/profiles | ~25 迁移 + ~15 新增 |
| 4 | 3 | 全仓 | 验收清单 |

## 备注

- openai_tests 102 个测试的迁移在 2a 一次完成，是最大单步 commit，需重点 review
- 3c 删除 opencode_go.rs，protocol 字符串 `opencode-go` 保留（映射同一 Profile）
- aliyun.rs 文生图（DashScope 原生）不在重构范围，3b 仅改 chat 委托路径
