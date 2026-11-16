# OpenAI 流式 usage 提前终止丢失修复设计

日期：2026-11-17

## 1. 背景

使用 CommandCode（`https://api.commandcode.ai/provider/`，OpenAI 兼容网关）提供的
GLM（`z-ai/glm-5.3-flash`）与 DeepSeek（`deepseek/deepseek-v4.1-flash`）模型时，
visp 不返回 token usage：`ChatEvent::UsageInfo` 全 0，Langfuse / metrics 中
`gen_ai.usage.*` 为 0。

### 1.1 调查结论

- CommandCode 服务端**正常返回 usage**。直接 curl 复现（与 visp 同款请求参数
  `stream_options.include_usage: true`），SSE 帧顺序为：

  ```text
  1-4  内容 chunk（无 usage）
  5    choices=[{finish_reason:"stop"}]，usage=None     ← finish 帧
  6    choices=[]，usage={prompt_tokens:…, completion_tokens:…}  ← 独立 usage 帧
  7    [DONE]
  ```

  即 OpenAI 官方风格：usage 在 finish 帧**之后**的独立 `choices: []` 帧上。
  帧内容本身可以被 `parse_openai_sse_data_with_profile` 的默认
  `extract_chunk_usage` 正确解析（`profile.rs:69-91`），**解析不是问题**。

- 根因在 visp 流状态机的**终止时序竞态**：
  1. `openai.rs:972` — `Finish` 事件（finish 帧）一到就置
     `state.stream_ended = true`，注释"无需等待底层流关闭"；
  2. `openai.rs:1122-1236` — 主循环 `[C]`：`stream_ended` 后立即发射
     `UsageInfo`（此时 totals 仍为 0）→ `OutputMetadata` → `Done` →
     `return None`，流终止，`[D]`（`openai.rs:1239`）不再读取；
  3. 若 usage 帧与 finish 帧恰好落在同一批网络读取（同一 `buf` 中已含完整
     `\n\n` 帧），`[A]`（`openai.rs:1057-1103`）会继续解析，usage 能侥幸拿到；
     一旦 usage 帧在下一个 TCP 读取中到达，**永远不会被读取** → UsageInfo 全 0。

- 竞态在 CommandCode 场景下几乎必现：本地代理（`127.0.0.1:10080`）逐帧投递，
  finish 帧与 usage 帧总是分属不同读取。

### 1.2 为什么其他模型不受影响

| 配置 | usage 位置 | 结果 |
|---|---|---|
| CommandCode（`protocol=openai`） | finish 帧之后的独立 `choices:[]` 帧 | ❌ 被 finish 提前终止丢掉 |
| DeepSeek 官方（`protocol=deepseek`） | usage 挂在 finish 帧本身 | ✅ 同帧同批读取 |
| BigModel / GLM 官方（`protocol=bigmodel`） | usage 挂在带 `finish_reason` 的尾 chunk 上 | ✅ 同帧同批读取 |

注意：OpenAI 官方直连同样存在该竞态，只是网络时序上常被同批读取掩盖，
本修复对所有"独立 usage 帧"风格的 OpenAI 兼容服务商一并生效。

## 2. 目标

- finish_reason 到达后不再立即终止 SSE 流，保证流尾独立 usage 帧被读取；
- 不引入挂流风险（对不发 `[DONE]` 且不关闭连接的异常网关要有兜底）；
- 不改变现有事件序列（`UsageInfo` 仍只发一次，位于 `OutputMetadata` 之前）；
- Anthropic wire 路径不动。

## 3. 方案

### 3.1 状态机改动（`crates/visp-llm/src/openai.rs`）

`StreamState` 新增两个字段：

```rust
finish_seen: bool,       // 已收到 finish_reason，等待流尾
finish_seen_at: Instant, // 收到 finish_reason 的时刻（drain 超时基准）
```

**改动 1 — `Finish` 事件不再直接置 `stream_ended`**（`openai.rs:972`）：

```rust
// 旧
state.stream_ended = true;
// 新
state.finish_seen = true;
state.finish_seen_at = Instant::now();
```

语义：`stream_ended` 只由三种情况置位——`StreamEnd`（收到 `data: [DONE]`，
`openai.rs:1003`）、底层流 EOF（`openai.rs:1267`）、以及 3.2 的 drain 超时。

**改动 2 — 收尾前提不变**：`[C]`（`openai.rs:1122`）仍以 `stream_ended` 为
唯一收尾触发条件，事件序列与一次发射语义（`usage_emitted` 等）完全不变。

**改动 3 — `[D]` 读取加 drain 超时兜底**（`openai.rs:1239`）：

```rust
let fut = state.stream.next();
if state.finish_seen {
    // finish 后等待流尾最多 DRAIN_TIMEOUT，防止异常网关
    // 不发 [DONE] 且不关连接导致流挂起
    let deadline = state.finish_seen_at + DRAIN_TIMEOUT;
    match tokio::time::timeout_at(deadline, fut).await {
        Ok(next) => /* 原有处理 */,
        Err(_elapsed) => state.stream_ended = true, // 超时收尾
    }
} else {
    /* 原有处理 */
}
```

`DRAIN_TIMEOUT` 常量取 3s（CommandCode 实测 finish→[DONE] 间隔 <100ms，
3s 足够宽松；后续如需要可提升为 Profile/extra 配置项）。

### 3.2 附带修复 — EOF 残留 buf 不再丢弃

现状 EOF 分支（`openai.rs:1267`）置 `stream_ended` 后直接收尾，`buf` 中残留的
不完整 SSE 块（缺尾随空行的 `data: {...}` 行）被丢弃。usage 帧恰为流最后一帧时
会因此丢失。附带处理：EOF 时若 `buf` 非空，先对残留内容按行做一次
`parse_openai_sse_data_with_profile` 解析（把行内容临时补 `\n\n` 分帧），
再进入收尾。

### 3.3 不改动项

- `UsageAccumulator`（`openai/usage.rs`）累加/差分语义不变；
- Anthropic 流路径（`anthropic.rs`）不变；
- `[C]` 中 `UsageInfo` / `OutputMetadata` / `Done` 的一次发射顺序不变；
- 重试、取消传播逻辑不变（`finish_seen` 不影响取消：上游 drop stream 即终止）。

## 4. 兼容性与风险

| 场景 | 行为 |
|---|---|
| finish 帧与 usage 帧同批读取 | 与现状一致，usage 正常 |
| usage 帧在后续读取 | **修复点**：继续读取直到 [DONE]/EOF，usage 正常 |
| finish 后网关不发 [DONE] 且不关连接 | drain 超时 3s 后收尾，最多延迟 3s |
| usage 帧缺尾随空行（EOF 收尾） | 附带修复（3.2）兜底 |
| 上游中途断流 / 网络错误 | 现状不变（报错，usage 丢弃） |
| BigModel / DeepSeek 官方等尾帧自带 usage | 无行为变化 |

## 5. 测试计划

- 单元测试（`openai.rs` 现有 stream 测试基础上新增）：
  1. **帧序竞态回归**：mock 字节流分两次 read 投递——第一次 finish 帧、
     第二次 usage 帧 + `[DONE]`，断言 `UsageInfo` 的 input/output 非零；
  2. **drain 超时**：finish 帧后流永不结束，断言 ~3s 后收尾且 `UsageInfo` 全 0
     （不挂死）；
  3. **EOF 残留**：最后一批字节为缺尾随空行的 usage chunk，断言 usage 被解析；
  4. 现有全部 OpenAI stream 测试通过（BigModel / DeepSeek 形态不受影响）。
- 手动验收：`visp` 使用 CommandCode GLM / DeepSeek 模型跑一轮对话，
  `UsageInfo` / Langfuse `gen_ai.usage.*` 非零。

## 6. 涉及文件

- `crates/visp-llm/src/openai.rs`（基类状态机修复：`Finish` 处理、`[D]` drain 超时、EOF 残留解析）
- `crates/visp-llm/src/openai/profiles/commandcode.rs`（新增 CommandCode Profile：当前全部默认扩展点，语义占位）
- `crates/visp-llm/src/factory.rs`（注册 `commandcode` protocol）
- `crates/visp-config/src/config.rs`（WIRE_MATRIX 增加 `commandcode` → OpenAi）
- `crates/visp-llm/Cargo.toml`（tokio 增加 `test-util` feature，供 paused 时钟测试 drain 超时）
- `docs/learn/llm-usage-reporting-vendors.md`（可选：补充 CommandCode 帧序实测记录）

## 7. 实施记录（2026-11-17）

- 基类修复按 §4/§5 落地，三个回归测试全部通过；
- 按评审意见新增独立 `CommandCodeProfile`（显式占位，行为 = 默认 OpenAI 官方），
  并在工厂与 wire 矩阵注册 `commandcode` protocol；
- 测试结果：visp-llm 324 通过 / visp-config 240 通过 / clippy 无告警。
