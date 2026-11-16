# 主流 LLM 服务 Anthropic 兼容端点调研（wire = anthropic 能力矩阵）

> 调查日期：2026-11-15。目的：为 wire × vendor 二维拆分
> （`docs/design/2026-11-14-visp-design-wire-vendor-split.md`）提供
> "哪些 vendor 支持 anthropic wire、其 usage 上报与缓存字段有何差异" 的依据。
> 前置调研：`docs/learn/llm-usage-reporting-vendors.md`（下称"用量调研"）。
>
> 核实方式：官方文档（Mintlify `.md` 直读 / OpenAPI schema / 源码）+ 端点连通性实测
> （无密钥 POST 探测：401 = 路由存在，404 = 路由不存在）。

## 0. 结论速览

| Vendor | anthropic 端点 | 实测 | 流式 usage 位置 | 缓存字段 | 错误信封 | count_tokens |
|---|---|---|---|---|---|---|
| OpenAI 官方 | 无 | — | — | — | — | — |
| Volcengine Ark | `https://ark.cn-beijing.volces.com/api/v3/messages`（Coding Plan 为 `api/plan/v3/messages`） | 401 ✓ | `message_delta` 覆盖快照（用量调研 §2.3） | `cache_read/creation_input_tokens` | OpenAI 风格 | 未确认 |
| DashScope | **无**（`/api/v2/messages`、`/compatible-mode/v1/messages` 均 404） | 404 ✗ | — | — | — | — |
| opencode zen | `https://opencode.ai/zen/v1/messages` | 401 ✓ | `message_delta`（按上游透传） | 透传上游 | Anthropic 风格 | 未确认 |
| Command Code | `https://api.commandcode.ai/provider/v1/messages` | 文档 ✓ | `message_delta` | 透传上游 | — | 未确认 |
| DeepSeek | `https://api.deepseek.com/anthropic`（`/anthropic/v1/messages`） | 401 ✓ | `message_delta` 累计口径 | `cache_read`（自动缓存）；`cache_creation` **恒 0** | Anthropic 风格 | ✓（401 非 404） |
| 智谱 GLM | `https://open.bigmodel.cn/api/anthropic`（国内）/ `https://api.z.ai/api/anthropic`（海外） | 401 ✓ | 官方未公开字段文档，需实测 | 未公开 | OpenAI 风格 | 未确认 |
| Kimi | `https://api.moonshot.cn/anthropic`（`/anthropic/v1/messages`） | 401 ✓ | `message_delta`（OpenAPI 全量定义） | `cache_creation.ephemeral_5m/1h` 全明细 | OpenAI 风格 | **无**（404） |
| vLLM | `<server>/v1/messages` + `/v1/messages/count_tokens` | 源码 ✓ | `message_start` + `message_delta` 均带 usage | 需 `--enable-prompt-tokens-details`，否则缺省 | Anthropic 风格 | ✓ |
| llama.cpp | **无**（源码树无 anthropic 相关文件） | 源码 ✗ | — | — | — | — |

## 1. OpenAI 官方

不提供 Anthropic 兼容端点。OpenAI 生态自有的 Chat/Responses 协议，见用量调研 §1。

## 2. Volcengine Ark（豆包方舟）

- 端点：`https://ark.cn-beijing.volces.com/api/v3/messages`
  （实测 401，路由存在；Coding Plan 专用网关 `api/plan/v3/messages` 同样存在）。
- 错误信封为 **OpenAI 风格**（`{"error":{"code":...,"message":...,"type":...}}`），
  不是 Anthropic 的 `{"type":"error","error":{...}}`。
- 流式 usage 行为已在用量调研 §2.3 核实：`message_start.message.usage` 初始化快照，
  `message_delta.usage` 为累计口径**覆盖**快照（不与快照相加），
  输入 token 在 `message_start` 即已确定。

## 3. 阿里云 DashScope（百炼 / Qwen）

- **无 Anthropic 兼容端点**。实测 `https://dashscope.aliyuncs.com/api/v2/messages`
  与 `/compatible-mode/v1/messages` 均返回 404（空响应体）。
- Qwen 生态走 OpenAI 兼容 + DashScope 原生协议（用量调研 §3）。
  visp 的 `aliyun` vendor 不应注册 anthropic wire。

## 4. opencode zen（OpenCode Inference API）

- 端点：`https://opencode.ai/zen/v1/messages`（实测 401，路由存在）。
- 错误信封为 **Anthropic 风格**（`{"type":"error","error":{"type":"authentication_error",...}}`）。
- 网关按上游协议透传：Anthropic 协议请求的 usage 在 `message_delta`
  （用量调研 §4）；缓存字段随上游模型而定，网关不改写。

## 5. Command Code（Provider API）

- 端点：`https://api.commandcode.ai/provider/v1/messages`（用量调研 §5）。
- 流式 usage 无需 opt-in，`message_delta` 必定上报；同时兼容
  `stream_options.include_usage`（对 anthropic wire 无意义，仅 OpenAI wire 相关）。
- usage/缓存字段随所路由的上游模型协议透传。

## 6. DeepSeek

- 端点：base_url `https://api.deepseek.com/anthropic`，完整路径
  `/anthropic/v1/messages`（实测 401）；`/anthropic/v1/messages/count_tokens`
  路由同样存在（401 非 404）。
- 错误信封为 **Anthropic 风格**。
- 认证：`x-api-key` 或 `Authorization: Bearer` 均可；`anthropic-version` 被忽略；
  `anthropic-beta` 在 `/messages` 上被忽略（仅 Files API 需 `files-api-2025-04-14`）。
- 模型映射：`claude-opus*` → `deepseek-v4-pro`；其余 `claude*` → `deepseek-flash`；
  非 claude 前缀的未知模型名返回 400。
- usage 字段（官方 Messages API reference 定义）：
  - `input_tokens`：不含缓存的输入；总输入 = `input_tokens` + `cache_read_input_tokens`
    + `cache_creation_input_tokens`；
  - `cache_read_input_tokens`：自动上下文缓存的命中数；
  - `cache_creation_input_tokens`：**恒为 0**（Anthropic 式显式缓存写入不使用，
    缓存全自动）——`cache_control` 字段被忽略；
  - `output_tokens`：含 thinking tokens；`message_delta` 中为**累计值**（非增量）；
  - `output_tokens_details.thinking_tokens`：思考开启时存在；
  - `usage.server_tool_use`（web search）：非流式读响应体；流式读**最终
    `message_delta.usage.server_tool_use` 的累计计数**（`message_start` 不含）。
- 请求侧要点：`thinking` 支持 enabled/disabled（`adaptive` 视为 enabled，
  `budget_tokens` 被忽略）；`top_k`/`container`/`mcp_servers` 被忽略。

## 7. 智谱 GLM（Z.AI / bigmodel）

- 端点：国内 `https://open.bigmodel.cn/api/anthropic`、海外
  `https://api.z.ai/api/anthropic`（均实测 401，路由存在）。
- 官方定位为 "Claude API 兼容"：现有 Anthropic SDK 只改 base_url + api_key +
  模型名（如 `glm-5.3`）即可迁移；官方提供 Claude Code 接入指南。
- **官方未公开 anthropic wire 的 usage 字段文档**（docs.bigmodel.cn / docs.z.ai
  均只有集成指南，无 Messages API 字段参考）。按标准 Anthropic 协议预期为
  `message_start` 快照 + `message_delta` 覆盖，缓存字段形态需实测确认
  （OpenAI wire 上 GLM 的缓存字段为 `prompt_tokens_details.cached_tokens`，
  anthropic wire 上大概率映射为 `cache_read_input_tokens`，未验证）。
- 错误信封为 OpenAI 风格（`{"error":{"message":...,"type":"401"}}`）。

## 8. 月之暗面 Kimi（Moonshot）

- 端点：base_url `https://api.moonshot.cn/anthropic`（实测 401）；
  **无** `/anthropic/v1/messages/count_tokens`（实测 404）。
- 错误信封为 OpenAI 风格。
- 官方提供完整 OpenAPI 定义（`platform.kimi.com/docs/api/messages.md`），
  是各家中对 Anthropic 协议**还原度最高**的：
  - 流式事件全集：`message_start`（含完整 message+usage）/ `content_block_start`
    / `content_block_delta`（`text_delta` / `thinking_delta` / `signature_delta` /
    `input_json_delta`）/ `message_delta`（usage 为累计口径）/ `message_stop`；
  - `stop_reason` 枚举含 `refusal`（内容安全审查）；
  - usage：`input_tokens`（不含缓存）+ `cache_read_input_tokens` +
    `cache_creation_input_tokens`；`cache_creation.ephemeral_5m_input_tokens` /
    `ephemeral_1h_input_tokens` 明细**必返**（与官方 API 不同，两档字段总是存在）；
  - `output_tokens_details.thinking_tokens`（推理用量，OpenAI 风格扩展字段）。
- 缓存写入控制：**仅顶层** `cache_control` 生效
  （`{"type":"ephemeral","ttl":"5m"|"1h"}`）；`messages` 消息体内的
  `cache_control` 标记**被忽略**——与官方 Anthropic 协议的差异点，visp
  发送缓存标记时必须放在请求顶层。不传时默认按 5m 档读写缓存。

## 9. vLLM

- 端点：OpenAI 兼容服务器上直接挂载 `/v1/messages` 与
  `/v1/messages/count_tokens`（源码：`vllm/entrypoints/anthropic/api_router.py`），
  与 `/v1/chat/completions` 并存，无需额外启动参数即可用。
- 源码位置：`vllm/entrypoints/anthropic/{api_router,protocol,serving}.py`；
  测试：`tests/entrypoints/anthropic/`（协议转换、错误映射、tool 等）。
- 流式 usage（`serving.py` 的 `_build_anthropic_usage`）：
  - `message_start` 与 `message_delta` 均携带 usage（`message_delta` 为最终值）；
  - 口径换算：vLLM 内部 `prompt_tokens` 是总输入，anthropic wire 上
    `input_tokens = prompt_tokens - cache_read - cache_creation`；
  - `cache_read_input_tokens` / `cache_creation_input_tokens` 从
    `prompt_tokens_details.cached_tokens` / `created_cache_tokens` 映射而来，
    **依赖服务端启动参数 `--enable-prompt-tokens-details`**；未开启时缓存字段
    缺省（usage 仍返回基础 input/output）。
- 其余兼容性（近期 PR 佐证活跃维护）：Anthropic SDK 1.x 兼容、认证错误
  Anthropic 信封、client tools（anthropic-defined）、连续 assistant 消息合并、
  非法 tool 参数报错等。

## 10. llama.cpp

- **无 Anthropic 支持**：master 分支源码树（`tools/server/`）中无任何
  anthropic 相关文件；服务器仅提供 OpenAI Chat/Completions（及 Responses）
  兼容端点。visp 的 llama.cpp 场景不能使用 anthropic wire。

## 11. visp 落地建议（wire × vendor 能力矩阵）

1. **可注册 anthropic wire 的 vendor**：`anthropic`（官方）、`ark`、
   `deepseek`、`kimi`、`bigmodel`（含 z.ai 同端点形态）、`opencode`、
   `commandcode`（OpenAI 兼容网关；vLLM 等自建网关统一归入
   `openai` + 自定义 base_url）。
   **不可注册**：`aliyun`（DashScope 无端点）、OpenAI 官方、llama.cpp。
2. **usage 解析统一规则**（所有支持者一致，无需 vendor 特判）：
   `message_start.message.usage` 初始化快照 + `message_delta.usage` 覆盖
   （累计口径，不累加）；`message_stop` 后为最终值；流中断时若已收到
   `message_delta` 则采用之，否则标记"未采集"。
3. **缓存字段差异**（anthropic wire 内部仍需 vendor 感知的点）：
   - 官方 / Kimi：`cache_creation` 两档明细（Kimi 恒返两字段，官方按需）；
   - DeepSeek：`cache_creation_input_tokens` 恒 0，缓存命中全在
     `cache_read_input_tokens`，且 `cache_control` 被忽略（不要发缓存标记）；
   - vLLM：缓存字段依赖 `--enable-prompt-tokens-details`，缺失时按 0 处理；
   - GLM：未公开，实测确认前按"可能缺失"容错。
4. **缓存标记发送位置**：官方协议走 `messages` 内 `cache_control`；
   **Kimi 只认顶层 `cache_control`**（消息内的会被忽略）；DeepSeek 忽略。
   visp 的缓存标记注入策略需按 vendor 分支。
5. **错误信封两种风格**：Anthropic 风格（官方/DeepSeek/zen/vLLM）与
   OpenAI 风格（Ark/Kimi/GLM）。visp 的错误解析在 anthropic wire 上
   仍需兼容两种形态（不能只按 wire 判定信封格式）。
6. **count_tokens**：vLLM 与 DeepSeek 提供，Kimi 明确没有，其余未确认——
   visp 的 token 预估功能需按 vendor 降级为本地估算。
7. **模型名差异**：DeepSeek 接受 `claude*` 名并做映射（其余未知名 400）；
   其他 vendor 均要求自家模型名。visp 配置层应校验模型名与 vendor 匹配。
