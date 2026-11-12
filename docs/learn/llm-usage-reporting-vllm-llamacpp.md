# vLLM / llama.cpp OpenAI 兼容接口的 token 用量返回机制

> 调查日期：2026-11-12。目的：为 visp 的 LLM provider 层增加 usage 统计兼容。
> 结论均经过文档（Context7）与源码双重核实，llama.cpp 部分直接阅读了 master 分支源码。

## 1. vLLM

### 1.1 非流式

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

### 1.2 流式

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

## 2. llama.cpp

> 源码核实于 master 分支 `tools/server/`（2026-11 重构后的多文件布局）。

### 2.1 非流式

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

### 2.2 流式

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

## 3. 共同行为总结

| 维度 | vLLM | llama.cpp |
|---|---|---|
| 非流式 usage | 始终返回 | 始终返回 |
| 流式默认 | 不返回 usage | 不返回 usage（字段缺失） |
| 流式开启方式 | `stream_options.include_usage` 或 `--enable-force-include-usage` | `stream_options.include_usage` |
| 尾 chunk 格式 | `choices: []` + `usage`，随后 `[DONE]` | 同左 |
| 缓存命中 | `num_cached_tokens` / `prompt_tokens_details.cached_tokens` | `prompt_tokens_details.cached_tokens` |
| 私有扩展 | `continuous_usage_stats`（逐 chunk usage）、`metrics` | `timings` 对象 |
| `stream != true` 时传 stream_options | 400 拒绝 | 忽略 |

## 4. visp 兼容落地建议

1. **请求侧**：流式请求统一携带 `stream_options: {"include_usage": true}`；非流式直接读 `resp.usage`。
2. **解析侧**：SSE 解析器识别「`choices` 为空数组且带 `usage` 的尾 chunk」——这是
   vLLM / llama.cpp / OpenAI 官方 API 三方一致的格式；同时容忍 usage 缺失
   （旧版 llama.cpp、不支持的网关、未开启 force 的 vLLM）。
3. **防御**：少数 provider 对 `stream_options` 返回 400，可降级重试一次（去掉该字段）。
4. **缓存统计**：优先读 `usage.prompt_tokens_details.cached_tokens`（两家通用），
   vLLM 场景可回退读 `usage.num_cached_tokens`；可映射到 visp 的 context cache 指标
   （与 `docs/design/` 中上下文管理章节的 cache 命中观测衔接）。
5. **口径提醒**：llama.cpp 的 `total_tokens` 已包含 cached tokens，做成本/限额统计时
   不要再叠加 cache 命中数，避免重复计数。
