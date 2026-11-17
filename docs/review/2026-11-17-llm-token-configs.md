# LLM token 配置项调查：max_tokens / max_context_tokens / thinking_budget_tokens

> 调查日期：2026-11-17
> 背景：三个配置项职责易混淆，本文档梳理各自的定义、默认值、消费方与交互关系，并记录发现的配置入口不一致问题。
> 结论均已对照源码核实（关键公式与钳制逻辑逐行确认）。

## 更新记录

- **2026-11-17 起，配置项 `max_tokens` 已改名为 `max_output_tokens`**（语义：单次生成的最大输出 token 数）。TOML 旧键 `max_tokens`（写在 `[[llm.models]]` 中）经 serde alias 继续兼容。
- 以下外部协议名保持不变：LLM API 请求体 wire 键 `"max_tokens"`、finish_reason `"max_tokens"`、span 字段 `gen_ai.request.max_tokens`。
- 正文保留调查时点的旧名（作为历史事实），阅读时请按上述映射替换。

---

## 总览

| 配置项 | 默认值 | 进请求体？ | 管上下文裁剪？ | 生效的配置位置 |
|---|---|---|---|---|
| `max_tokens`（已改名 `max_output_tokens`，见更新记录） | 4096 | ✅ | ✅（作为输出预留） | 仅 `[[llm.models]]` |
| `max_context_tokens` | 128_000 | ❌ | ✅（预算基数） | 仅 `[[llm.models]]` |
| `thinking_budget_tokens` | None（不启用） | ✅（仅 Anthropic 线） | ❌ | `[llm]` 与 `[[llm.models]]` 均可 |

一句话关系：

```
上下文裁剪：  可用输入 = max_context_tokens − max(max_tokens, 4000)
              （max_tokens 被钳到 ≤ 75% × max_context_tokens）
Anthropic：   thinking_budget 必须 < max_tokens，否则钳到 max_tokens − 1
```

---

## 1. `max_tokens` — 单次生成的最大输出 token 数（双重角色）

### 定义

| 位置 | 形态 | 说明 |
|---|---|---|
| `crates/visp-config/src/config.rs:449` | `LlmConfig.max_tokens: u32` | 运行时结构，默认 4096（`:499`） |
| `crates/visp-config/src/config.rs:314` | `LlmModelConfig.max_tokens: Option<u32>` | daemon.toml `[[llm.models]]`，`None`=未设置 |
| `crates/visp-config/src/config.rs:535` | `ModelInfo.max_tokens: Option<u32>` | orchestrator 解析结果，供 sub-agent/vision 覆盖 |
| proto | `optional uint32 max_tokens = 3`（visp.proto:78-80） | 默认 4096 |
| CLI | — | 无独立 flag |

⚠️ **`LlmSection`（config.rs:178-196）没有 `max_tokens` 字段——顶层 `[llm] max_tokens` 写法已不生效**，只能写在 `[[llm.models]]`，或经 proto/CLI 传入。

### 填充路径

- `build_llm_config_from_model`（config.rs:1475-1507）：`model_cfg.max_tokens.unwrap_or(4096)`
- `proto_to_llm_config`（config.rs:1251-1253）：proto `Some` 则覆盖
- `apply_model_override`（config.rs:1348-1350）：模型覆盖时写回
- `merge_session_config`（config.rs:1432-1437）、`apply_config_update`（config.rs:1572-1576）：**哨兵比较**——仅当当前值仍等于默认 4096 时才用模型配置填充（见 §5 问题 1）

### 消费方

1. **请求体**：OpenAI `"max_tokens"`（openai.rs:131-137）、Anthropic `"max_tokens"`（anthropic.rs:98-104）
2. **thinking 合规钳位的上限**：anthropic.rs:78-90（见 §3）
3. **上下文裁剪的输出预留**：`agent_loop.rs:287` 把 `ctx.config.max_tokens` 作为 `output_tokens` 传给 `PromptBuilder::build`（prompt.rs:63），进入 `DefaultContextTrimmer::trim` 的预算公式（visp-context/src/lib.rs:109-115，见 §2）
4. **可观测性 span**：openai.rs:1585、anthropic.rs:726 记录 `gen_ai.request.max_tokens`
5. **截断检测/续写**（读 provider 的 finish_reason，不读配置值）：
   - `agent_loop.rs:36-50`：`MAX_TRUNCATED_CONTINUATIONS = 1`，被 `max_tokens` 截断的最终回答自动续写一次，再截断则报错
   - `agent_loop.rs:1042-1049`、`1187-1195`、`2286-2311`：`finish_reason == "length" | "max_tokens"` → `StreamDecision::Truncated`
   - `openai.rs:24`、`997-1004`：识别被 max_tokens 截断的不完整 tool_call JSON，补 `[tool call truncated due to max_tokens limit, please retry]`

---

## 2. `max_context_tokens` — 上下文窗口预算，只管裁剪，不发请求

### 定义

| 位置 | 形态 | 说明 |
|---|---|---|
| `crates/visp-config/src/config.rs:451` | `LlmConfig.max_context_tokens: u32` | 默认 128_000（`:500`） |
| `crates/visp-config/src/config.rs:316` | `LlmModelConfig.max_context_tokens: Option<u32>` | per-model |
| proto | `optional uint32 max_context_tokens = 5`（visp.proto:89-91） | 用于上下文裁剪决策 |

⚠️ 同样**顶层 `[llm] max_context_tokens` 写法已不生效**（`docs/review/2026-11-12-design-implementation-status.md:67` 已记录）。代码库中没有按模型名内置的 context_window 对照表，统一 fallback 128k。

### 消费方（唯一：上下文裁剪）

调用链：

```
agent_loop.rs:279-289  PromptBuilder::build(..., Some(ctx.config.max_context_tokens), ctx.config.max_tokens, ctx.context_trimmer)
  └ prompt.rs:96-99     if let Some(max_ctx) { trimmer.trim(&filtered, max_ctx, system_tokens, output_tokens) }
      └ visp-context/src/lib.rs:31-105  DefaultContextTrimmer::trim
```

**预算公式**（visp-context/src/lib.rs:109-115，已逐行核实）：

```rust
capped_output = output_tokens.min(max_context_tokens * 3 / 4)
available     = max_context_tokens.saturating_sub(capped_output.max(4_000))
history_budget = available.saturating_sub(system_overhead)
```

- 即使 `max_tokens >= max_context_tokens` 也不会出现 0 预算（回归测试 visp-context/src/lib.rs:438-445：128k/128k → 32k）
- **三段式裁剪**（visp-context/src/lib.rs:43-103）：HEAD 5 轮 + TAIL 10 轮受保护，MIDDLE 用 `drop_old_turns` 丢弃旧轮次；极端情况 `keep_head_and_tail`；最后对 Tool 消息按字符数截断
- 裁剪参数在 daemon 启动时固定注入（visp-daemon/src/main.rs:307-312）：`head_turns: 5, tail_turns: 10, tool_output_max_chars: 8_000`
- 日志：agent_loop.rs:300-307 打印 `budget = max_context_tokens`、`max_output_tokens`
- Token 估算为近似值：visp-core/src/message.rs:402-408，1 token ≈ 4 字符

**不参与**：任何请求体字段、任何压缩/摘要（代码库中不存在 compaction/summarize 功能）。

---

## 3. `thinking_budget_tokens` — Claude thinking 模式的思考预算（仅 Anthropic 线生效）

### 定义（三种写法，最终统一进 `LlmConfig.extra["thinking_budget_tokens"]` 字符串）

| 位置 | 形态 | 说明 |
|---|---|---|
| `crates/visp-config/src/config.rs:180-182` | `LlmSection.thinking_budget_tokens: Option<u32>` | TOML `[llm] thinking_budget_tokens`，**顶层写法生效**；注释："Claude thinking 模式预算 token 数（如 2048）" |
| `crates/visp-config/src/config.rs:318` | `LlmModelConfig.thinking_budget_tokens: Option<u32>` | per-model，优先级最高 |
| `LlmConfig.extra` map | key `thinking_budget_tokens`（字符串） | 运行时唯一载体；proto 无独立字段（visp.proto:82-87 说明其为 extra 常用 key） |
| CLI | `visp-tui --thinking-budget <u32>`（visp-tui/src/main.rs:34, 179-189） | 写入 `extra` |

默认值：`None`（不启用 thinking）。

### 注入点

- `build_llm_config_from_model`（config.rs:1480-1482）：per-model → extra
- `daemon_default_extra`（config.rs:1382-1392）：`[llm.extra]` → 全局 `thinking_budget_tokens` → 默认模型 per-model（后者覆盖）
- `merge_session_config`（config.rs:1444-1447）：session 创建时 per-model 注入
- `apply_config_update`（config.rs:1588-1592）：`/model` 切换时注入
- `service.rs:219-230`：启动时合并 `[llm.extra]` 与全局 `thinking_budget_tokens`，`or_insert` 保证已注入的 per-model 优先

### 消费方（仅 Anthropic wire，anthropic.rs:66-96，已逐行核实）

1. 从 `config.extra.get("thinking_budget_tokens")` 取字符串并 `parse::<u32>()`，非法值 warn 后忽略（`:71`）
2. 合规处理：
   - `budget >= max_tokens` → 钳制为 `max_tokens - 1`，warn（`:79-85`）
   - `max_tokens == 0` → 跳过 thinking，保持原 temperature（`:91-94`）
   - 有效时**强制 `temperature = 1.0`**（`:89`，Anthropic API 要求）
3. 请求体（anthropic.rs:141-146）：

```json
"thinking": { "type": "enabled", "budget_tokens": <clamped> }
```

4. 请求日志：anthropic.rs:810 打印 `thinking_budget`

**OpenAI 线完全不消费该键**：openai.rs 只认 `extra["enable_thinking"]`（openai.rs:238-251）与 profile 的 reasoning 策略；`openai/profiles/*`、`aliyun.rs` 中均无 `thinking`/`budget` 引用。

测试：crates/visp-llm/src/anthropic_tests.rs:1757-1806（强制温度 1.0；8000/12800 与 8000/8000 都钳到 7999；4096 保留；非法值/0 max_tokens 跳过）。

---

## 4. 三者交互结论

1. **`max_tokens` 双重角色**：既是发给 LLM 的请求字段（openai.rs:134 / anthropic.rs:102），又是上下文裁剪时的输出预留（agent_loop.rs:287 → visp-context/src/lib.rs:43）。
2. **`max_context_tokens` 不进入请求体**，只决定裁剪预算；与 `max_tokens` 的关系是 `available = max_context_tokens − max(max_tokens, 4000)`，且 `max_tokens` 被钳到 ≤ 75% of `max_context_tokens`，保证至少 25% 留给输入。即使 `max_tokens >= max_context_tokens` 也不会出现 0 预算（回归测试 visp-context/src/lib.rs:438-445）。
3. **`max_tokens` 与 `thinking_budget_tokens` 不做相加**：Anthropic 语义要求 thinking 预算包含在 `max_tokens` 内，因此只有"比较 + 钳制"：`budget >= max_tokens → max_tokens - 1`，并强制 `temperature=1.0`；`max_tokens=0` 时直接禁用 thinking。thinking 预算不参与裁剪公式。
4. **裁剪公式与 thinking 无关**：thinking 输出属于 `max_tokens` 内的部分，裁剪时只预留 `max_tokens` 总额即可。

---

## 5. 发现的问题（待讨论是否修复）

### 问题 1：哨兵值耦合（中）

`merge_session_config`（config.rs:1432-1443）、`apply_config_update`（config.rs:1572-1581）、`service.rs:395-399` 都用"当前值仍等于默认 4096/128k"作为哨兵来判断是否应用模型配置。**后果**：若默认模型本身配置了 `max_tokens = 8192`，切换到别的模型时新模型的 `max_tokens` 不会被应用（8192 ≠ 4096 哨兵）。`max_context_tokens` 同理。

建议：改用 `Option<u32>` 显式记录"用户是否显式设置过"，消除哨兵比较。

### 问题 2：配置入口不一致（低）

- `max_tokens` / `max_context_tokens`：只认 `[[llm.models]]`，顶层 `[llm]` 写法静默失效（`LlmSection` 无字段，serde 不会报错，用户无感知）
- `thinking_budget_tokens`：顶层 `[llm]` 与 `[[llm.models]]` 都认

三个语义相近的 token 配置项入口规则不统一，配置心智成本高。且顶层写法失效是静默的——用户写了 `[llm] max_tokens = 8192` 会以为生效了，实际仍为 4096。

建议：统一入口（三个都支持顶层 + per-model，或都只认 per-model）；若维持现状，至少在 `[llm]` 段解析时对未知键 `max_tokens`/`max_context_tokens` 打 warn，避免静默失效。
