# 主流 LLM 服务流式 token 用量返回机制（云端服务商 + 本地推理引擎）

> Anthropic 兼容端点（wire = anthropic）专项调研见
> `docs/learn/anthropic-compat-vendors.md`（2026-11-15）。

> 调查日期：2026-11-12。目的：为 visp 的 LLM provider 层增加 usage 统计兼容。
> 调研范围：
> 云端服务商——OpenAI 官方、Volcengine Ark（豆包方舟）、阿里云 DashScope（百炼/Qwen）、
> opencode zen（OpenCode Inference API）、Command Code（Provider API）、
> DeepSeek、智谱 GLM（Z.AI）、月之暗面 Kimi（Moonshot）；
> 本地推理引擎——vLLM、llama.cpp（结论均经过文档（Context7）与源码双重核实，
> llama.cpp 部分直接阅读了 master 分支源码）。

## 1. OpenAI 官方

- 非流式：响应体始终携带 `usage`。
- 流式：默认不返回 usage。请求带 `stream_options: {"include_usage": true}` 后，
  服务端在 `data: [DONE]` 之前追加一个 `choices: []`（空数组）的数据块，
  其 `usage` 为整次请求用量；其余所有内容 chunk 的 `usage` 为 `null`。

**返回值示例**（流式，`stream_options: {"include_usage": true}`）：

```text
data: {"id":"chatcmpl-abc123","object":"chat.completion.chunk","created":1700000000,"model":"gpt-5","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-abc123","object":"chat.completion.chunk","created":1700000000,"model":"gpt-5","choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-abc123","object":"chat.completion.chunk","created":1700000000,"model":"gpt-5","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":null}

data: {"id":"chatcmpl-abc123","object":"chat.completion.chunk","created":1700000000,"model":"gpt-5","choices":[],"usage":{"prompt_tokens":9,"completion_tokens":12,"total_tokens":21,"prompt_tokens_details":{"cached_tokens":0,"audio_tokens":0},"completion_tokens_details":{"reasoning_tokens":0,"audio_tokens":0}}}

data: [DONE]
```

要点：开启 `include_usage` 后**每个**内容 chunk 都显式带 `"usage": null`；
独立的用量块 `choices` 为空数组，`usage` 为整次请求的最终值。
未开启 `include_usage` 时，内容 chunk 连 `usage` 字段都不出现。

## 2. Volcengine Ark（豆包方舟）

### 2.1 Chat API（`/chat/completions`）

- **标准路径**：同 OpenAI，`stream_options.include_usage: true` → `[DONE]` 前
  独立用量块（整次请求用量）。
- **独有扩展**：`stream_options.chunk_include_usage: true` → 每个数据块都携带
  **截至当前时刻的累计** usage。客户端只保留最新值即可得到最终用量，
  **不得逐块相加**。
- **例外模型**：`deepseek-v4-1-flash-economy-260910` 不受 `include_usage` 控制，
  默认在携带 `finish_reason` 的数据块中返回 usage，无独立用量块。

**返回值示例**：

标准路径（`stream_options: {"include_usage": true}`，同 OpenAI）：

```text
data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"你好"},"finish_reason":null}],"usage":null}

data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":null}

data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":10,"completion_tokens":15,"total_tokens":25,"prompt_tokens_details":{"cached_tokens":0},"completion_tokens_details":{"reasoning_tokens":0}}}

data: [DONE]
```

累计路径（`stream_options: {"chunk_include_usage": true}`，每个 chunk 带**截至当前**的累计值）：

```text
data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"你"},"finish_reason":null}],"usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}}

data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"好"},"finish_reason":null}],"usage":{"prompt_tokens":10,"completion_tokens":2,"total_tokens":12}}

data: {"id":"0b0000...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":15,"total_tokens":25}}

data: [DONE]
```

注意累计路径下**最后一个内容 chunk 的 usage 才是最终值**，逐块相加会翻倍。

### 2.2 Responses API

- 流式 usage 在**终态事件**的 `response.usage` 中：
  `response.completed` / `response.incomplete` / `response.failed`。

**返回值示例**（终态事件）：

```text
event: response.completed
data: {"type":"response.completed","sequence_number":12,"response":{"id":"resp_...","status":"completed","usage":{"input_tokens":12,"output_tokens":34,"total_tokens":46,"input_tokens_details":{"cached_tokens":0},"output_tokens_details":{"reasoning_tokens":0}}}}
```

中间过程事件（`response.output_text.delta` 等）不携带 usage。

### 2.3 Messages API（Anthropic 兼容）

- `message_start.message.usage`：初始化快照；
- `message_delta.usage`：覆盖快照（累计口径，不与快照相加）；
- `message_stop` 之后快照为最终值。若流中断，快照标记为
  "未最终确认"（而非记 0）。

**返回值示例**：

```text
event: message_start
data: {"type":"message_start","message":{"id":"msg_...","role":"assistant","usage":{"input_tokens":25,"output_tokens":1,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"你好"}}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":25,"output_tokens":15,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}

event: message_stop
data: {"type":"message_stop"}
```

要点：`message_delta.usage.output_tokens` 是**最终输出总量**（覆盖而非累加
`message_start` 里的 1）；输入 token 在 `message_start` 就已确定。

## 3. 阿里云 DashScope（百炼 / Qwen）

### 3.1 OpenAI 兼容模式（`compatible-mode/v1`）

- 同 OpenAI：`stream_options: {"include_usage": true}` →
  **最后一个 chunk** 的 `choices` 为空数组，`usage` 在该 chunk。
- 官方示例注释明确：`include_usage` 为 true 时，最后 chunk 的 `choices`
  字段是空列表，应跳过内容处理，从 `chunk.usage` 取用量。

**返回值示例**（流式，`stream_options: {"include_usage": true}`）：

```text
data: {"id":"chatcmpl-...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"你好"},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":null}

data: {"id":"chatcmpl-...","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":10,"completion_tokens":20,"total_tokens":30,"prompt_tokens_details":{"cached_tokens":0},"completion_tokens_details":{"reasoning_tokens":0}}}

data: [DONE]
```

### 3.2 DashScope 原生协议

- 流式最后一个 output chunk 直接携带 `usage`
  （`input_tokens` / `output_tokens` / `total_tokens`），无需额外参数。
- 原生协议相关参数：`incremental_output`（增量输出）、`tool_stream`
  （复杂工具参数流式化）。

**返回值示例**（原生协议，流式最后一个 chunk）：

```json
{
  "output": {
    "choices": [
      {
        "finish_reason": "stop",
        "message": { "role": "assistant", "content": "你好，很高兴认识你。" },
        "index": 0
      }
    ]
  },
  "usage": {
    "input_tokens": 12,
    "output_tokens": 100,
    "total_tokens": 112,
    "input_tokens_details": { "cached_tokens": 0 },
    "output_tokens_details": { "reasoning_tokens": 0 }
  },
  "request_id": "9c7c1a3e-..."
}
```

要点：原生协议的字段名是 `input_tokens` / `output_tokens`，与 OpenAI 兼容
模式的 `prompt_tokens` / `completion_tokens` 不同；中间 chunk 不带 usage
（或带累计值，以 `incremental_output` 配置为准），以最后一个 chunk 为准。

## 4. opencode zen（OpenCode Inference API）

- 网关即 OpenAI 兼容：`https://opencode.ai/inference/v1/chat/completions` 等。
- 用量字段按上游协议区分：OpenAI / Anthropic 协议走 `usage`，
  Gemini 走 `usageMetadata`。
- 流式上报位置：最后一个 usage chunk（OpenAI）、`response.completed`
  （Responses）、`message_delta`（Anthropic）。
- 扩展：响应附带 `opencode.*` 附加字段；`opencode.allowance` 响应头
  携带 Go 订阅剩余额度。

**返回值示例**：按上游协议原样透传——OpenAI 协议流式同第 1 章示例
（独立 `choices: []` 用量块），Anthropic 协议同第 2.3 节示例，
Gemini 协议流式 usage 在 `usageMetadata` 中随 chunk / 终态帧上报。

## 5. Command Code（Provider API）

- 端点：
  - `https://api.commandcode.ai/provider/v1/chat/completions`（OpenAI Chat）
  - `/provider/v1/responses`（OpenAI Responses）
  - `/provider/v1/messages`（Anthropic）
  - `/provider/v1/models`
- **流式 usage 无需 opt-in**：每个流的末尾必定上报——
  Chat Completions → 最后一个 usage chunk；
  Responses → `response.completed`；
  Anthropic → `message_delta`。
- 同时兼容 `stream_options: {"include_usage": true}`。
- 注意：
  - Go 套餐无 API 访问权限（403 `upgrade_required`），GOAT 及以上可用；
  - ZDR 通过请求头 `x-cmd-zdr: 1` 开启；模型无 ZDR 上游时返回
    422 `cmd_zdr_no_providers`；
  - 决策模型 `typesafe/jev` 走独立端点 `v1/systemone`，永不流式。

**返回值示例**：三种协议分别同第 1 章（Chat Completions）、第 2.2 节
（Responses）、第 2.3 节（Messages）的示例；另注意 Chat 流的每个 chunk
可能附带 `opencode.*` 附加字段，解析 usage 时忽略即可。

## 6. DeepSeek

- 端点：`https://api.deepseek.com/chat/completions`（OpenAI 兼容）。
- 非流式：响应体始终携带 `usage`。
- 流式：支持 `stream_options: {"include_usage": true}`，但行为与 OpenAI
  **有一处关键差异——不发独立的 usage-only chunk**：
  - 无论是否设置 `include_usage`，`data: [DONE]` 之前的**最后一个 chunk**
    都会携带 usage；
  - 该 chunk 的 `choices` 恰好一个元素，**不携带新内容**，且
    `finish_reason` 非 null；
  - `include_usage=true` 时，其余 chunk 均带 `usage: null` 字段；
    缺省/为 false 时其余 chunk 无 usage 字段。
- 缓存：磁盘上下文缓存默认开启、无需配置。usage 中缓存命中信息见
  `prompt_cache_hit_tokens` / `prompt_cache_miss_tokens`（历史字段），
  新版同时提供 `prompt_tokens_details.cached_tokens`；推理 token 见
  `completion_tokens_details.reasoning_tokens`。

**返回值示例**（流式，`stream_options: {"include_usage": true}`）：

```text
data: {"id":"chatcmpl-...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"你好"},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-...","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1024,"completion_tokens":64,"total_tokens":1088,"prompt_tokens_details":{"cached_tokens":512},"prompt_cache_hit_tokens":512,"prompt_cache_miss_tokens":512,"completion_tokens_details":{"reasoning_tokens":32}}}

data: [DONE]
```

要点：**没有** `choices: []` 的独立用量块——usage 挂在最后一个内容 chunk
（`finish_reason` 非 null、`delta` 无新内容）上。解析逻辑应为
"遇到 `finish_reason` 的 chunk 就记录 usage"，而不是"等空 choices 块"。
非流式响应体同上结构，`usage` 位于顶层。

## 7. 智谱 GLM（Z.AI / bigmodel）

- 端点：`https://api.z.ai/api/paas/v4/chat/completions`
  （国内 `https://open.bigmodel.cn/api/paas/v4/chat/completions`）。
- 非流式：响应体始终携带 `usage`。
- 流式：**无需任何 opt-in 参数**，usage 必定上报，但位置同样与 OpenAI
  约定不同——挂在**携带 `finish_reason` 的最后一个内容 chunk** 上：
  - 该 chunk `choices[0]` 存在，`delta` 为空（`role`/空 `content`），
    `finish_reason: "stop"`；
  - `usage` 位于该 chunk 顶层；其后直接 `data: [DONE]`，
    **没有** `choices: []` 的独立用量块；
  - 其余内容 chunk 无 usage 字段。
- 缓存：usage 含 `prompt_tokens_details.cached_tokens`（命中缓存的
  输入 token 数）。
- 思考模式：`thinking: {"type": "enabled"}` 开启；推理内容走
  `delta.reasoning_content` 增量。

**返回值示例**（流式，来自官方 Streaming 文档，`glm-5.3`）：

```text
data: {"id":"1","created":1677652288,"model":"glm-5.3","choices":[{"index":0,"delta":{"content":"Spring"},"finish_reason":null}]}

data: {"id":"1","created":1677652288,"model":"glm-5.3","choices":[{"index":0,"delta":{"content":" comes"},"finish_reason":null}]}

data: {"id":"1","created":1677652288,"model":"glm-5.3","choices":[{"index":0,"delta":{"content":" with"},"finish_reason":null}]}

...

data: {"id":"1","created":1677652288,"model":"glm-5.3","choices":[{"index":0,"finish_reason":"stop","delta":{"role":"assistant","content":""}}],"usage":{"prompt_tokens":8,"completion_tokens":262,"total_tokens":270,"prompt_tokens_details":{"cached_tokens":0}}}

data: [DONE]
```

要点（与示例逐项对应）：

- 中间内容 chunk **没有** `usage` 字段（不是 `usage: null`）；
- 最后一个 chunk：`choices[0]` 存在、`delta` 只剩 `{"role":"assistant","content":""}`、
  `finish_reason: "stop"`，`usage` 挂在该 chunk 顶层；
- 其后直接 `data: [DONE]`，无独立用量块；
- 思考模式下中间 chunk 的 `delta.reasoning_content` 先于 `delta.content` 到达；
- 非流式响应体顶层 `usage` 结构相同（`prompt_tokens` / `completion_tokens` /
  `total_tokens` / `prompt_tokens_details.cached_tokens`）。

## 8. 月之暗面 Kimi（Moonshot）

- 端点：`https://api.moonshot.cn/v1/chat/completions`（OpenAI 兼容，
  `platform.kimi.com` 文档站）。
- 非流式：响应体始终携带 `usage`。
- 流式：**标准 OpenAI 行为**——`stream_options: {"include_usage": true}`
  后，`data: [DONE]` 之前出现一个 `choices: []` 的独立统计块，
  总用量位于其顶层 `usage`；其余内容 chunk 不带 usage。
- 缓存（Cache Write，kimi-k3.1-pro / kimi-k3.1-pro-highspeed / kimi-k3）：
  - `usage.prompt_tokens` 始终为总输入 token 数；
  - `prompt_tokens_details.cached_tokens`（缓存读取）与
    `prompt_tokens_details.cache_write_tokens`（缓存写入）及未缓存部分
    互斥，三者之和等于 `prompt_tokens`；
  - 流式下完整缓存明细仅在最后一个 chunk 的 usage 中返回；
  - 缓存写入通过 `prompt_cache_options: {"mode": "implicit", "ttl": "5m"|"1h"}`
    控制，默认开启 5m 档。
- 推理模型：先返回 `delta.reasoning_content` 再返回 `delta.content`；
  `completion_tokens_details.reasoning_tokens` 记录推理用量。

**返回值示例**（流式，来自官方 Streaming 文档，`kimi-k3.1-pro`，
`stream_options: {"include_usage": true}`）：

```text
data: {"id":"cmpl-1305b94c570f447fbde3180560736287","object":"chat.completion.chunk","created":1698999575,"model":"kimi-k3.1-pro","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}

data: {"id":"cmpl-1305b94c570f447fbde3180560736287","object":"chat.completion.chunk","created":1698999575,"model":"kimi-k3.1-pro","choices":[{"index":0,"delta":{"content":"你好"},"finish_reason":null}]}

...

data: {"id":"cmpl-1305b94c570f447fbde3180560736287","object":"chat.completion.chunk","created":1698999575,"model":"kimi-k3.1-pro","choices":[],"usage":{"prompt_tokens":19,"completion_tokens":11,"total_tokens":30,"prompt_tokens_details":{"cached_tokens":0,"cache_write_tokens":0},"completion_tokens_details":{"reasoning_tokens":0}}}

data: [DONE]
```

要点（来自官方 Context Caching 文档的 usage 字段迁移表）：

- 标准 OpenAI 形态：独立用量块 `choices: []`，usage 为整次请求最终值；
- 缓存三明细互斥且之和等于 `prompt_tokens`：
  `prompt_tokens_details.cached_tokens`（缓存读取）+
  `prompt_tokens_details.cache_write_tokens`（缓存写入）+ 未缓存部分；
  流式下该明细**仅在最后 usage chunk 完整出现**；
- Responses API 对应字段：`usage.input_tokens` +
  `usage.input_tokens_details.cached_tokens` / `cache_write_tokens`；
- Anthropic Messages API 对应字段：`usage.cache_read_input_tokens` /
  `usage.cache_creation_input_tokens`（此时 `usage.input_tokens` 不含缓存部分）；
- 精确区分 5m/1h 写入可读响应头 `Msh-Usage-Cache-Write-Tokens-5m` /
  `Msh-Usage-Cache-Write-Tokens-1h`；
- 思考模型 chunk：`delta.reasoning_content` 先于 `delta.content` /
  `delta.tool_calls` 到达（SDK 类型未声明该字段，需容错读取）。

## 9. vLLM

### 9.1 非流式

响应**始终**携带 `usage` 字段（内部类型 `UsageInfo`）：

```json
{
  "usage": {
    "prompt_tokens": 44,
    "completion_tokens": 48,
    "total_tokens": 92,
    "prompt_tokens_details": {
      "cached_tokens": 0,
      "created_cache_tokens": 0,
      "multimodal_tokens": null
    },
    "completion_tokens_details": { "reasoning_tokens": 0 },
    "num_cached_tokens": 0,
    "num_cache_creation_tokens": 0
  }
}
```

要点：

- `prompt_tokens_details` 受服务端启动参数 `--enable-prompt-tokens-details` 控制，未开启时为 `null`
  （源码：`vllm/entrypoints/openai/chat_completion/serving.py` 的 `_make_prompt_tokens_details`）。
- `num_cached_tokens` / `num_cache_creation_tokens` 是 vLLM 的顶层扩展字段，与
  `prompt_tokens_details.cached_tokens` 信息重叠，解析时二选一即可。

### 9.2 流式

- 默认**不返回** usage。启用方式二选一：
  1. 请求带 `stream_options: {"include_usage": true}`；
  2. 服务端启动参数 `--enable-force-include-usage`（同时强制开启 include_usage 与 continuous_usage_stats）。
- 判定逻辑源码（`vllm/entrypoints/serve/utils/api_utils.py`）：

  ```python
  def should_include_usage(stream_options, enable_force_include_usage):
      if enable_force_include_usage:
          return True, True
      if stream_options:
          include_usage = bool(stream_options.include_usage)
          include_continuous_usage = include_usage and bool(stream_options.continuous_usage_stats)
      else:
          include_usage, include_continuous_usage = False, False
      return include_usage, include_continuous_usage
  ```

- 开启后，在所有内容 chunk 之后追加**一个独立的尾 chunk**：`choices: []`（空数组）+ `usage` 字段，
  其后才是 `data: [DONE]`。中间的内容 chunk 不带 usage。
- vLLM 私有扩展 `stream_options.continuous_usage_stats: true` 可让**每个** chunk 都携带 usage（增量累计值）。
- 请求校验：`stream != true` 时传 `stream_options` 会被 400 拒绝。

## 10. llama.cpp

> 源码核实于 master 分支 `tools/server/`（2026-11 重构后的多文件布局）。

### 10.1 非流式

`usage` 始终存在（源码：`tools/server/server-task.cpp` 的
`server_task_result_cmpl_final::usage_json_oaicompat()`）：

```json
{
  "usage": {
    "completion_tokens": 48,
    "prompt_tokens": 44,
    "total_tokens": 92,
    "prompt_tokens_details": { "cached_tokens": 0 }
  }
}
```

- `prompt_tokens_details.cached_tokens` 即 KV cache 命中数（`n_prompt_tokens_cache`）。
- llama.cpp 私有字段：响应还附带 `timings` 对象（`prompt_n`、`cache_n`、`predicted_n`、
  `prompt_per_second`、`predicted_per_second` 等），流式下仅最后一个 chunk 携带（或请求
  `timings_per_token` 时每个 chunk 携带）。
- 注意 README 提示：上下文总 token = `prompt_n + cache_n + predicted_n`，
  与 `usage.total_tokens` 的口径不完全一致（cached 部分计入 prompt_tokens）。

### 10.2 流式

源码：`tools/server/server-task.cpp` `to_json_oaicompat_chat_stream()`：

- 正常内容 chunk **完全不带 usage 字段**（不是 `usage: null`，是字段缺失）。
- 请求带 `stream_options: {"include_usage": true}` 时（`task_params.include_usage`，
  定义于 `tools/server/server-task.h`），追加一个尾 chunk：

  ```json
  {
    "choices": [],
    "id": "chatcmpl-...",
    "object": "chat.completion.chunk",
    "usage": { "completion_tokens": 48, "prompt_tokens": 44, "total_tokens": 92,
               "prompt_tokens_details": { "cached_tokens": 0 } }
  }
  ```

  源码注释明确说明这是遵循 OpenAI 规范
  （chat_streaming/streaming-choices：含 usage 的最后 chunk `choices` 为空数组）。
- 之后仍发送 `data: [DONE]`。

## 11. 共同行为总结

| 维度 | OpenAI | Ark | DashScope | zen | Command Code | DeepSeek | GLM | Kimi | vLLM | llama.cpp |
|---|---|---|---|---|---|---|---|---|---|---|
| 非流式 usage | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 | 始终返回 |
| 流式默认 | 不返回 | 不返回 | 不返回 | 上报 | **始终上报** | 上报（尾 chunk） | **上报（尾 chunk）** | 不返回 | 不返回 | 不返回（字段缺失） |
| 流式开启 | `include_usage` | `include_usage` / `chunk_include_usage` | `include_usage`（兼容模式） | 无需 | 无需 | `include_usage`（可选） | 无需 | `include_usage` | `include_usage` 或 `--enable-force-include-usage` | `include_usage` |
| 尾 chunk 格式 | `choices: []` + `usage` | 同左（economy 例外见 2.1） | 同左（兼容模式） | 同左 | 同左 | **带 `finish_reason` 的内容 chunk** | **带 `finish_reason` 的内容 chunk** | 同 OpenAI | 同 OpenAI | 同 OpenAI |
| 逐 chunk 累计 | 无 | `chunk_include_usage`（勿相加） | 无 | 无 | 无 | 无 | 无 | 无 | `continuous_usage_stats` | 无（`timings_per_token` 仅 timings） |
| 缓存命中 | `prompt_tokens_details.cached_tokens` | — | — | — | — | `prompt_cache_hit_tokens` / `cached_tokens` | `cached_tokens` | `cached_tokens` + `cache_write_tokens` | `num_cached_tokens` / `cached_tokens` | `cached_tokens` |
| 私有扩展 | — | — | 原生协议 `usage` | `opencode.*` | — | — | — | `prompt_cache_options` | `metrics` | `timings` |
| Anthropic 流 | — | `message_delta` 覆盖快照 | — | `message_delta` | `message_delta` | — | — | — | — | — |
| Responses 流 | — | 终态事件 `response.usage` | — | `response.completed` | `response.completed` | — | — | — | — | — |
| `stream != true` 时传 stream_options | 忽略 | 忽略 | 忽略 | 忽略 | 忽略 | 忽略 | 忽略 | 忽略 | **400 拒绝** | 忽略 |

尾 chunk 的两种形态：

- **形态 A（独立用量块）**：`choices: []` + 顶层 `usage`，在 `[DONE]` 前。
  OpenAI / Ark / DashScope 兼容模式 / zen / Command Code / Kimi / vLLM / llama.cpp 遵守。
- **形态 B（挂靠尾内容块）**：usage 挂在带 `finish_reason` 的最后一个
  内容 chunk 上，`choices` 非空。DeepSeek / GLM 遵守（DeepSeek 设
  `include_usage` 后其余 chunk 带 `usage: null`；GLM 完全无该字段）。

## 12. visp 兼容落地建议

1. **请求侧**：流式请求统一携带 `stream_options: {"include_usage": true}`；
   非流式直接读 `resp.usage`。解析尾 chunk 时**同时兼容两种形态**：
   - 形态 A：`choices` 为空数组且带 `usage` → 取该 chunk 的 usage；
   - 形态 B：`choices` 非空、`finish_reason` 非 null 且带 `usage` →
     取该 chunk 的 usage（注意该 chunk 无新内容，不要重复拼接正文）。
   两种形态取**最后出现者**即可，均不逐块累加；同时容忍 usage 缺失
   （旧版 llama.cpp、未开启 force 的 vLLM、不支持的网关）。
2. **厂商特判**（仅 3 处）：
   - Ark `chunk_include_usage`：若启用则取最后一个 usage 块，不累加；
   - Ark `deepseek-v4-1-flash-economy-260910`：从带 `finish_reason` 的
     chunk 取 usage；
   - DashScope 原生协议：最后一个 output chunk 直接取。
3. **Anthropic 协议**：`message_start` 初始化快照 + `message_delta` 覆盖，
   不累加；`message_stop` 后视为最终值。
4. **Responses API**：从终态事件取 `response.usage`；终态前断连标记
   "未采集"，不记 0。
5. **缓存统计**：优先读 `usage.prompt_tokens_details.cached_tokens`
   （vLLM / llama.cpp / DeepSeek / GLM / Kimi / OpenAI 通用）；vLLM 场景可
   回退读 `usage.num_cached_tokens`；Kimi 的 `cache_write_tokens` 可映射为
   缓存写入指标（与 `docs/design/` 上下文管理章节的 cache 命中观测衔接）。
6. **口径提醒**：llama.cpp 的 `total_tokens` 已包含 cached tokens，做
   成本/限额统计时不要再叠加 cache 命中数，避免重复计数。
7. **防御**：少数 provider 对 `stream_options` 返回 400 时，降级重试一次
   （去掉该字段）；Command Code 场景可直接省略该字段（其默认上报）；
   vLLM 在非流式请求携带 `stream_options` 会 400，注意请求侧只在
   `stream=true` 时附加该字段。
8. **中断口径**：流被取消/断连时，若已收到 usage 块则采用之，否则标记
   "未采集"而非 0，避免污染成本统计。
