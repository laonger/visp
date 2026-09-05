use async_trait::async_trait;
use futures::stream::{self, Stream, StreamExt};
use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use tracing::Instrument;
use tracing::field;
use visp_config::LlmConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, MessageType, Role, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};
use visp_observability::{LangfuseSpanConfig, init_span};

use crate::image_util;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::{RawUsage, UsageAccumulator};
use crate::util::{build_client, parse_retry_after, reqwest_error_chain};

pub mod profile;
pub mod profiles;
pub mod usage;

/// 检查 tool_call arguments 是否为合法 JSON（空字符串视为合法）。
/// 用于识别 max_tokens 截断导致的不完整 JSON，避免畸形 tool_call 污染会话历史。
fn is_valid_json_args(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(s).is_ok()
}

/// 回传历史时的 reasoning 一致性策略。
///
/// 部分网关（如 opencode zen 的 Console Go）在 thinking 模式下要求历史中
/// assistant 消息的 `reasoning_content` 保持一致：要么全部携带、要么全部缺失，
/// 否则间歇性返回 400。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningEchoPolicy {
    /// 现行为：assistant 消息按原样透传（有 reasoning_content 就带，没有就不带）。
    Passthrough,
    /// 补齐策略：若同批请求中至少一条 assistant 消息带 `reasoning_content`，
    /// 则为所有缺失该字段的 assistant 消息补 `"reasoning_content": ""`；
    /// 若整批 assistant 都没有该字段，则一条都不加。
    FillMissing,
}

/// 判断 400 响应是否为 reasoning_content 回传一致性错误。
///
/// 命中特征：响应体同时包含 `reasoning_content` 与 `must be passed back`
/// （大小写不敏感、包含匹配即可）。
fn is_reasoning_echo_error(status: u16, body: &str) -> bool {
    if status != 400 {
        return false;
    }
    let lower = body.to_lowercase();
    lower.contains("reasoning_content") && lower.contains("must be passed back")
}

/// 移除所有 assistant 消息的 `reasoning_content` 键（原地修改，不 clone Message）。
fn strip_reasoning_content(messages: &mut [serde_json::Value]) {
    for m in messages.iter_mut() {
        if m.get("role").and_then(|r| r.as_str()) == Some("assistant")
            && let Some(obj) = m.as_object_mut()
        {
            obj.remove("reasoning_content");
        }
    }
}

/// FillMissing 策略的收尾 pass：若至少一条 assistant 消息带 `reasoning_content`，
/// 则为所有缺失该字段的 assistant 消息补空字符串；否则一条都不加。
/// 只影响 assistant 消息，不触碰 system/user/tool。
fn fill_missing_reasoning(messages: &mut [serde_json::Value]) {
    let has_reasoning = messages.iter().any(|m| {
        m.get("role").and_then(|r| r.as_str()) == Some("assistant")
            && m.get("reasoning_content").is_some()
    });
    if !has_reasoning {
        return;
    }
    for m in messages.iter_mut() {
        if m.get("role").and_then(|r| r.as_str()) == Some("assistant")
            && m.get("reasoning_content").is_none()
        {
            m["reasoning_content"] = serde_json::Value::String(String::new());
        }
    }
}

/// 构建 OpenAI API 请求体（默认 OpenAI 官方 Profile）。
pub fn build_openai_request(
    messages: &[Message],
    tools: &[ToolDefinition],
    config: &LlmConfig,
) -> serde_json::Value {
    build_openai_request_with_profile(messages, tools, config, &profiles::OpenAiOfficialProfile)
}

/// 按 reasoning 回传策略构建 OpenAI API 请求体。
///
/// 兼容入口：等价于使用一个仅覆盖 [`OpenAiCompatProfile::reasoning_echo_policy`]
/// 的 Profile 调用 [`build_openai_request_with_profile`]。
pub fn build_openai_request_with_policy(
    messages: &[Message],
    tools: &[ToolDefinition],
    config: &LlmConfig,
    policy: ReasoningEchoPolicy,
) -> serde_json::Value {
    struct PolicyProfile(ReasoningEchoPolicy);
    impl OpenAiCompatProfile for PolicyProfile {
        fn reasoning_echo_policy(&self) -> ReasoningEchoPolicy {
            self.0
        }
    }
    build_openai_request_with_profile(messages, tools, config, &PolicyProfile(policy))
}

/// 按 Profile 构建 OpenAI API 请求体。
///
/// 顺序（D15）：extra 用户参数透传在前，`adjust_request_body()` 在后，
/// 键冲突时厂商赢。
pub fn build_openai_request_with_profile(
    messages: &[Message],
    tools: &[ToolDefinition],
    config: &LlmConfig,
    profile: &dyn OpenAiCompatProfile,
) -> serde_json::Value {
    let mut openai_messages =
        build_openai_messages_with_policy(messages, profile.reasoning_echo_policy());

    // 显式上下文缓存（阿里云百炼 Context Cache）：
    // extra 配置 `cache_control = "true"` 时，为最后一条 system 和最后一条 user
    // 消息添加 `cache_control: {"type": "ephemeral"}` 标记，缓存公共前缀
    // （系统提示词 + 对话历史），降低后续请求的输入计费与延迟。
    if config
        .extra
        .get("cache_control")
        .is_some_and(|v| v == "true")
    {
        apply_cache_control(&mut openai_messages);
    }

    let mut request = serde_json::json!({
        "model": config.model,
        "messages": openai_messages,
        "max_tokens": config.max_output_tokens,
        "temperature": config.temperature,
        "stream": true,
    });

    // usage 请求参数由 Profile 决定（D9），不再解析 extra `stream_options`。
    match profile.usage_request_options() {
        UsageRequestOptions::StreamOptions => {
            request["stream_options"] = serde_json::json!({"include_usage": true});
        }
        UsageRequestOptions::ChunkIncludeUsage => {
            // 火山方舟独有扩展：嵌套在 stream_options 内（调研文档 §2.1）。
            request["stream_options"] = serde_json::json!({"chunk_include_usage": true});
        }
        UsageRequestOptions::None => {}
    }

    // 添加工具定义（use_tool = false 时不携带）
    if config.use_tool && !tools.is_empty() {
        let openai_tools: Vec<serde_json::Value> = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        request["tools"] = serde_json::Value::Array(openai_tools);
    }

    // tool_choice（通过 extra 配置）
    // 支持: "auto" / "none" / "required" / 或 JSON 对象 {"type":"function","function":{"name":"..."}}
    if let Some(tool_choice) = config.extra.get("tool_choice") {
        if tool_choice.starts_with('{') {
            match serde_json::from_str::<serde_json::Value>(tool_choice) {
                Ok(val) => {
                    request["tool_choice"] = val;
                }
                Err(e) => {
                    tracing::warn!("invalid tool_choice JSON {:?}: {e}", tool_choice);
                }
            }
        } else {
            request["tool_choice"] = serde_json::Value::String(tool_choice.clone());
        }
    }

    // 从 extra 配置读取参数
    // response_format
    if let Some(response_format) = config.extra.get("response_format")
        && response_format == "json_object"
    {
        request["response_format"] = serde_json::json!({ "type": "json_object" });
    }

    // seed
    if let Some(seed) = config.extra.get("seed") {
        match seed.parse::<u64>() {
            Ok(n) => {
                request["seed"] = serde_json::json!(n);
            }
            Err(e) => {
                tracing::warn!("invalid seed value {:?}: {e}", seed);
            }
        }
    }

    // frequency_penalty / presence_penalty / top_p
    if let Some(val) = config.extra.get("frequency_penalty") {
        match val.parse::<f64>() {
            Ok(n) => {
                request["frequency_penalty"] = serde_json::json!(n);
            }
            Err(e) => {
                tracing::warn!("invalid frequency_penalty value {:?}: {e}", val);
            }
        }
    }
    if let Some(val) = config.extra.get("presence_penalty") {
        match val.parse::<f64>() {
            Ok(n) => {
                request["presence_penalty"] = serde_json::json!(n);
            }
            Err(e) => {
                tracing::warn!("invalid presence_penalty value {:?}: {e}", val);
            }
        }
    }
    if let Some(val) = config.extra.get("top_p") {
        match val.parse::<f64>() {
            Ok(n) => {
                request["top_p"] = serde_json::json!(n);
            }
            Err(e) => {
                tracing::warn!("invalid top_p value {:?}: {e}", val);
            }
        }
    }

    // enable_thinking（DeepSeek 等模型：true 启用思考，false 关闭）
    if let Some(val) = config.extra.get("enable_thinking") {
        match val.as_str() {
            "true" => {
                request["enable_thinking"] = serde_json::json!(true);
            }
            "false" => {
                request["enable_thinking"] = serde_json::json!(false);
            }
            _ => {
                tracing::warn!("invalid enable_thinking value {:?}", val);
            }
        }
    }

    // D15：厂商修正作用于 extra 透传完成的 body，键冲突时厂商赢。
    profile.adjust_request_body(&mut request);

    request
}

/// 构建 OpenAI 兼容的 headers
pub fn build_openai_headers(api_key: &str) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        "application/json".parse().unwrap(),
    );
    headers.insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {}", api_key).parse().unwrap(),
    );
    headers.insert(reqwest::header::USER_AGENT, "visp/0.1.0".parse().unwrap());
    headers
}

/// 将 visp-core Message 转换为 OpenAI Chat API 消息格式
///
/// 规则：
/// - System 角色使用 `role: "system"`
/// - Tool 角色使用 `role: "tool"` + `tool_call_id`
/// - User 消息 content 为字符串
/// - Assistant 消息可包含 content、tool_calls 和 extra_blocks 中的扩展字段
///   （如 thinking，部分 OpenAI 兼容模型支持）
///
/// 等价于 [`build_openai_messages_with_policy`] 使用 [`ReasoningEchoPolicy::Passthrough`]。
pub fn build_openai_messages(messages: &[Message]) -> Vec<serde_json::Value> {
    build_openai_messages_with_policy(messages, ReasoningEchoPolicy::Passthrough)
}

/// 按 reasoning 回传策略构建 OpenAI Chat API 消息格式。
///
/// [`ReasoningEchoPolicy::FillMissing`] 会在收尾 pass 中补齐缺失的
/// `reasoning_content`（详见策略定义），其余行为与 Passthrough 完全一致。
pub fn build_openai_messages_with_policy(
    messages: &[Message],
    policy: ReasoningEchoPolicy,
) -> Vec<serde_json::Value> {
    let mut result = build_openai_messages_raw(messages);
    if policy == ReasoningEchoPolicy::FillMissing {
        fill_missing_reasoning(&mut result);
    }
    result
}

/// 基础消息构建（不含 reasoning 补齐策略）。
/// 为 OpenAI messages 添加阿里云百炼显式上下文缓存标记。
///
/// 百炼 Context Cache（显式缓存）规则：
/// - 在消息 content 上添加 `"cache_control": {"type": "ephemeral"}` 标记
/// - 缓存块 = 从 messages 数组开头到标记处的内容（至少 1024 token）
/// - 单请求最多 4 个标记；从标记处向前检查最多 20 个 content 块
/// - 工具定义上的标记会被忽略，只能加在消息 content 上
///
/// 这里给最后一条 system（系统提示词）和最后一条 user（对话历史前缀）
/// 打标记：system 是稳定公共前缀，user 标记覆盖整个历史，命中时大部分
/// 输入 token 按缓存价格计费（创建 125%、命中 10%，隐式缓存为 20%）。
///
/// 注意：显式缓存与隐式缓存互斥 —— 请求携带 cache_control 标记后，
/// 服务端按显式缓存规则处理该请求。
fn apply_cache_control(openai_messages: &mut [serde_json::Value]) {
    // 最后一条 system 消息：content 转为带 cache_control 的文本块数组
    if let Some(sys) = openai_messages
        .iter_mut()
        .rev()
        .find(|m| m["role"] == "system")
        && let Some(text) = sys["content"].as_str()
    {
        sys["content"] = serde_json::json!([{
            "type": "text",
            "text": text,
            "cache_control": {"type": "ephemeral"},
        }]);
    }

    // 最后一条 user 消息：同样打标记。多模态 content 数组（含 image_url）
    // 保持原样，避免破坏结构。
    if let Some(usr) = openai_messages
        .iter_mut()
        .rev()
        .find(|m| m["role"] == "user")
        && let Some(text) = usr["content"].as_str()
    {
        usr["content"] = serde_json::json!([{
            "type": "text",
            "text": text,
            "cache_control": {"type": "ephemeral"},
        }]);
    }
}

fn build_openai_messages_raw(messages: &[Message]) -> Vec<serde_json::Value> {
    let mut result: Vec<serde_json::Value> = Vec::new();
    // 是否已出现过非 system 消息。之后再遇到的 system(上下文裁剪的省略提示、
    // doom-loop 守卫提示等)改为 user 角色原位发送:Qwen 等模型的 chat template
    // 只接受开头的 system,否则 400 "System message must be at the beginning."。
    // 保持原位(而不是像 anthropic 那样合并进 system prompt),既保留提示的位置语义,
    // 也不改变 system prompt 前缀,不破坏服务端前缀缓存。
    let mut seen_non_system = false;

    for msg in messages {
        if msg.role != Role::System {
            seen_non_system = true;
        }
        match msg.role {
            Role::System if seen_non_system => {
                result.push(serde_json::json!({
                    "role": "user",
                    "content": format!("[System notice] {}", msg.content),
                }));
            }
            Role::System => {
                result.push(serde_json::json!({
                    "role": "system",
                    "content": msg.content,
                }));
            }
            Role::User => {
                if msg.images.is_empty() {
                    result.push(serde_json::json!({
                        "role": "user",
                        "content": msg.content,
                    }));
                } else {
                    // Multimodal: text + images
                    let mut content: Vec<serde_json::Value> = Vec::new();
                    if !msg.content.is_empty() {
                        content.push(serde_json::json!({
                            "type": "text",
                            "text": msg.content,
                        }));
                    }
                    for img in &msg.images {
                        let data_uri = format!("data:{};base64,{}", img.mime_type, img.base64);
                        content.push(serde_json::json!({
                            "type": "image_url",
                            "image_url": { "url": data_uri },
                        }));
                    }
                    result.push(serde_json::json!({
                        "role": "user",
                        "content": content,
                    }));
                }
            }
            Role::Assistant => {
                let content: serde_json::Value = if msg.content.is_empty()
                    && msg.tool_calls.as_ref().is_some_and(|c| !c.is_empty())
                {
                    // OpenAI 规范：纯 tool_calls 消息 content 应为 null
                    serde_json::Value::Null
                } else if msg.kind == MessageType::Thinking {
                    // Thinking-only message: reasoning goes to reasoning_content,
                    // but content must be a non-null string (DeepSeek API requires
                    // content or tool_calls to be set).
                    serde_json::Value::String(String::new())
                } else {
                    serde_json::Value::String(msg.content.clone())
                };
                let mut assistant_msg = serde_json::json!({
                    "role": "assistant",
                    "content": content,
                });

                // 添加 tool_calls（如果有且非空 — OpenAI 拒绝空数组）
                if let Some(ref calls) = msg.tool_calls
                    && !calls.is_empty()
                {
                    let tool_calls: Vec<serde_json::Value> = calls
                        .iter()
                        .map(|tc| {
                            let args = if is_valid_json_args(&tc.arguments) {
                                tc.arguments.clone()
                            } else {
                                "{}".to_string()
                            };
                            serde_json::json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": args,
                                }
                            })
                        })
                        .collect();
                    assistant_msg["tool_calls"] = serde_json::Value::Array(tool_calls);
                }

                // 合并 extra_blocks（如 thinking）到 assistant message 顶层字段
                // 部分 OpenAI 兼容模型支持这些扩展字段（如 DeepSeek 的 reasoning_content）
                // 跳过 OpenAI 保留字段，避免意外覆盖
                const RESERVED_FIELDS: &[&str] = &["type", "role", "content", "tool_calls"];
                if let Some(ref blocks) = msg.extra_blocks {
                    for block in blocks {
                        if let Some(obj) = block.as_object() {
                            // Check if this is a thinking block and extract the reasoning text
                            let block_type = obj.get("type").and_then(|v| v.as_str());
                            let thinking_text = obj.get("thinking").and_then(|v| v.as_str());
                            if block_type == Some("thinking") {
                                if let Some(text) = thinking_text {
                                    assistant_msg["reasoning_content"] =
                                        serde_json::Value::String(text.to_string());
                                }
                                continue;
                            }
                            // For non-thinking blocks, merge keys as before
                            for (key, val) in obj {
                                if !RESERVED_FIELDS.contains(&key.as_str()) {
                                    assistant_msg[key] = val.clone();
                                }
                            }
                        }
                    }
                }

                result.push(assistant_msg);
            }
            Role::Tool => {
                let tool_call_id = msg.tool_call_id.as_deref().unwrap_or_else(|| {
                    tracing::warn!("Tool message without tool_call_id");
                    ""
                });
                result.push(serde_json::json!({
                    "role": "tool",
                    "tool_call_id": tool_call_id,
                    "content": msg.content,
                }));
            }
        }
    }

    result
}


/// OpenAI SSE 流解析的内部事件
#[derive(Debug)]
pub(crate) enum OpenAiStreamEvent {
    /// 文本增量
    TextDelta(String),
    /// 推理/思考内容增量（部分 OpenAI 兼容模型如 DeepSeek 支持）
    ReasoningDelta(String),
    /// 图片内容块（来自 LLM 输出的 image_url）
    ImageBlock {
        /// base64 数据（不含 `data:` 前缀），远程 URL 时为 None
        data: Option<String>,
        /// MIME 类型（远程 URL 时为空字符串）
        mime_type: String,
        /// 远程 URL（base64 时为 None）
        remote_url: Option<String>,
    },
    /// 工具调用开始（包含 id 和 name）
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    /// 工具调用参数增量
    ToolCallDelta { index: usize, arguments: String },
    /// 内容块结束，携带 finish_reason
    /// fields 保留用于调试，match 时用 `..` 忽略
    #[allow(dead_code)]
    Finish {
        index: usize,
        reason: Option<String>,
    },
    /// token 用量。
    /// `cost` 来自部分网关（如 opencode zen）的 usage 对象或流末尾非标准帧
    /// `{"choices":[],"cost":"0.0012"}`。
    Usage {
        input_tokens: u32,
        output_tokens: u32,
        cache_creation_input_tokens: u32,
        cache_read_input_tokens: u32,
        cost: Option<f64>,
    },
    /// 流结束标记 `[DONE]`
    StreamEnd,
    /// 跳过（忽略事件）
    Skip,
}

/// 解析单行 OpenAI SSE data（不含 `data: ` 前缀）
///
/// 返回事件列表：常规情况下单元素；`delta.content` 为数组时（OpenAI
/// 图片输出格式）可能返回多个事件（文本 + 图片）。
///
/// OpenAI SSE 格式：
/// ```text
/// data: {"id":"...","object":"chat.completion.chunk","choices":[{"delta":{"content":"Hello"},"index":0}]}
/// data: {"id":"...","object":"chat.completion.chunk","choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read_file","arguments":""}}]},"index":0}]}
/// data: [DONE]
/// ```
#[cfg(test)]
pub(crate) fn parse_openai_sse_data(data: &str) -> Result<Vec<OpenAiStreamEvent>, LlmError> {
    parse_openai_sse_data_with_profile(
        data,
        &profiles::OpenAiOfficialProfile,
        &reqwest::header::HeaderMap::new(),
    )
}

/// 按 Profile 解析单行 OpenAI SSE data。
pub(crate) fn parse_openai_sse_data_with_profile(
    data: &str,
    profile: &dyn OpenAiCompatProfile,
    response_headers: &reqwest::header::HeaderMap,
) -> Result<Vec<OpenAiStreamEvent>, LlmError> {
    if data == "[DONE]" {
        return Ok(vec![OpenAiStreamEvent::StreamEnd]);
    }
    if data.trim().is_empty() {
        return Ok(vec![OpenAiStreamEvent::Skip]);
    }

    let v: serde_json::Value = serde_json::from_str(data)
        .map_err(|e| LlmError::Stream(format!("parse openai data: {e}")))?;

    // usage 解析：提取走 Profile 扩展点（D8），cost 单独走 extract_cost（D10），
    // cache 由 map_cache_fields 统一填写（D7）。逐块提取、次数不限。
    // 注意：usage 分支不拦截同 chunk 中 delta 内容的解析。
    let mut usage_events: Vec<OpenAiStreamEvent> = Vec::new();
    let cost = profile.extract_cost(&v, response_headers);
    let extracted = profile.extract_chunk_usage(&v).or_else(|| {
        // 自定义 Profile 未在 extract_chunk_usage 内处理 cost-only 帧时兜底。
        cost.map(|cost| RawUsage {
            cost: Some(cost),
            ..RawUsage::default()
        })
    });
    if let Some(mut raw) = extracted {
        // cost 以带响应头的 extract_cost 结果为准（默认实现与 Profile 内一致）。
        raw.cost = cost;
        if raw.input_tokens > 0 || raw.output_tokens > 0 || raw.cost.is_some() {
            let (cache_read, cache_creation) = profile.map_cache_fields(&raw.raw_usage);
            usage_events.push(OpenAiStreamEvent::Usage {
                input_tokens: raw.input_tokens as u32,
                output_tokens: raw.output_tokens as u32,
                cache_creation_input_tokens: cache_creation as u32,
                cache_read_input_tokens: cache_read as u32,
                cost: raw.cost,
            });
        }
    }

    // 解析 choices
    let choices = match v.get("choices").and_then(|c| c.as_array()) {
        Some(arr) if !arr.is_empty() => arr,
        _ => {
            // 无内容 chunk：仅 usage（官方约定的最终 usage chunk）或 Skip
            return Ok(if usage_events.is_empty() {
                vec![OpenAiStreamEvent::Skip]
            } else {
                usage_events
            });
        }
    };

    let choice = &choices[0];
    let delta = &choice["delta"];
    let finish_reason = choice["finish_reason"].as_str().map(|s| s.to_string());
    let index = choice["index"].as_u64().unwrap_or(0) as usize;

    // 按 chunk 收集事件：同一个 delta 中可能同时存在 content / reasoning /
    // tool_calls / 旧式 function_call，必须各自 push 而非提前 return。
    // 语义约定：所有 delta 字段处理完毕后统一追加 usage，最后返回一次。
    let mut events: Vec<OpenAiStreamEvent> = Vec::new();

    // content（可以是字符串或数组：text + image_url）
    if let Some(content) = delta.get("content") {
        // 字符串形式（常规流式文本）
        if let Some(text) = content.as_str()
            && !text.is_empty()
        {
            events.push(OpenAiStreamEvent::TextDelta(text.to_string()));
        } else if let Some(items) = content.as_array() {
            // 数组形式（OpenAI 图片输出：text + image_url 块）
            let mut text_parts: Vec<String> = Vec::new();
            for item in items {
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                            text_parts.push(t.to_string());
                        }
                    }
                    Some("image_url") => {
                        let url = item
                            .get("image_url")
                            .and_then(|u| u.get("url"))
                            .and_then(|u| u.as_str())
                            .unwrap_or("");
                        if url.starts_with("data:") {
                            // data URI：提取 mime + base64，由调用方保存到磁盘
                            if let Some((mime, base64_data)) = image_util::parse_data_uri(url) {
                                events.push(OpenAiStreamEvent::ImageBlock {
                                    data: Some(base64_data),
                                    mime_type: mime,
                                    remote_url: None,
                                });
                            }
                        } else if url.starts_with("http://") || url.starts_with("https://") {
                            // 远程 URL：不下载，透传给上层
                            events.push(OpenAiStreamEvent::ImageBlock {
                                data: None,
                                mime_type: String::new(),
                                remote_url: Some(url.to_string()),
                            });
                        }
                    }
                    _ => {}
                }
            }
            if !text_parts.is_empty() {
                // 文本块排在图片事件之前，保持既有事件顺序
                events.insert(0, OpenAiStreamEvent::TextDelta(text_parts.join("")));
            }
        }
    }

    // reasoning_content（DeepSeek 等模型发送推理内容）
    if let Some(reasoning) = delta.get("reasoning_content").and_then(|c| c.as_str())
        && !reasoning.is_empty()
    {
        events.push(OpenAiStreamEvent::ReasoningDelta(reasoning.to_string()));
    }
    // 部分提供商使用 "reasoning" 字段
    if let Some(reasoning) = delta.get("reasoning").and_then(|c| c.as_str())
        && !reasoning.is_empty()
    {
        events.push(OpenAiStreamEvent::ReasoningDelta(reasoning.to_string()));
    }

    // tool_calls delta：数组内每个元素都要处理（不得只取第一个）
    if let Some(tool_calls) = delta.get("tool_calls").and_then(|t| t.as_array()) {
        for tc in tool_calls {
            let tc_index = tc["index"].as_u64().unwrap_or(0) as usize;
            let func = &tc["function"];

            // 有非空 id 表示新的工具调用开始
            if let Some(id) = tc.get("id").and_then(|i| i.as_str())
                && !id.is_empty()
            {
                let name = func["name"].as_str().unwrap_or("").to_string();
                events.push(OpenAiStreamEvent::ToolCallStart {
                    index: tc_index,
                    id: id.to_string(),
                    name,
                });
            }

            // 参数增量（可能与 id 同帧出现，此时两者都产出）
            if let Some(arguments) = func.get("arguments").and_then(|a| a.as_str())
                && !arguments.is_empty()
            {
                events.push(OpenAiStreamEvent::ToolCallDelta {
                    index: tc_index,
                    arguments: arguments.to_string(),
                });
            }
        }
    }

    // 旧式 function_call（无 id）：首帧给 name，后续帧给 arguments。
    // 合成一个稳定 id，使状态机可正常累积与发射。
    if let Some(fc) = delta.get("function_call") {
        if let Some(name) = fc.get("name").and_then(|n| n.as_str())
            && !name.is_empty()
        {
            events.push(OpenAiStreamEvent::ToolCallStart {
                index: 0,
                id: "call_legacy_0".to_string(),
                name: name.to_string(),
            });
        }
        if let Some(arguments) = fc.get("arguments").and_then(|a| a.as_str())
            && !arguments.is_empty()
        {
            events.push(OpenAiStreamEvent::ToolCallDelta {
                index: 0,
                arguments: arguments.to_string(),
            });
        }
    }

    // finish_reason 最后处理
    if let Some(reason) = finish_reason {
        events.push(OpenAiStreamEvent::Finish {
            index,
            reason: Some(reason),
        });
    }

    // 统一追加 usage 事件并返回一次
    if events.is_empty() {
        return Ok(if usage_events.is_empty() {
            vec![OpenAiStreamEvent::Skip]
        } else {
            usage_events
        });
    }
    events.extend(usage_events);
    Ok(events)
}

/// 按字符边界安全截取，最多取 `max_chars` 个字符。
///
/// 用于日志预览，避免在 UTF-8 多字节字符（如中文）中间切片导致 panic。
/// 返回切片，不分配新内存。
fn truncate_for_log(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

/// 将 OpenAI SSE 字节流转换为 ChatEvent 流（默认 OpenAI 官方 Profile）
///
/// 仅供测试使用的便捷入口；生产路径请调用 [`byte_stream_to_chat_events_with_profile`]。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn byte_stream_to_chat_events(
    byte_stream: impl Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static,
    start_time: std::time::Instant,
    span: tracing::Span,
    request_model: String,
    project_path: String,
    langfuse_capture_output: bool,
    langfuse_capture_max_chars: usize,
    langfuse_redact_secrets: bool,
) -> Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>> {
    byte_stream_to_chat_events_with_profile(
        byte_stream,
        start_time,
        span,
        request_model,
        project_path,
        langfuse_capture_output,
        langfuse_capture_max_chars,
        langfuse_redact_secrets,
        Arc::new(profiles::OpenAiOfficialProfile),
        reqwest::header::HeaderMap::new(),
        "openai".to_string(),
        "openai".to_string(),
        "openai".to_string(),
    )
}

/// 将 OpenAI SSE 字节流转换为 ChatEvent 流
///
/// OpenAI 的 SSE 格式简单：
/// - 每条消息以 `data: ` 开头，空行分隔
/// - 流结束标记为 `data: [DONE]`
/// - 每个 data 行可能包含 usage、choices 中的 text delta 或 tool calls delta
///
/// usage 的提取/语义由 `profile` 决定；`response_headers` 供 `extract_cost`
/// 读取厂商响应头（如额度信息）。
#[allow(clippy::too_many_arguments)]
fn byte_stream_to_chat_events_with_profile(
    byte_stream: impl Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static,
    start_time: std::time::Instant,
    span: tracing::Span,
    request_model: String,
    project_path: String,
    langfuse_capture_output: bool,
    langfuse_capture_max_chars: usize,
    langfuse_redact_secrets: bool,
    profile: Arc<dyn OpenAiCompatProfile>,
    response_headers: reqwest::header::HeaderMap,
    protocol: String,
    provider: String,
    wire: String,
) -> Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>> {
    let usage = UsageAccumulator::new(profile.usage_semantics());

    struct StreamState {
        stream: Pin<Box<dyn Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>>,
        buf: String,
        /// 跨 chunk 的不完整 UTF-8 尾字节缓冲（修复多字节字符被 TCP chunk 切坏的问题）
        pending_bytes: Vec<u8>,
        /// 累积中的工具调用: index -> (id, name, arguments)
        tool_acc: HashMap<usize, (String, String, String)>,
        /// 待发射的工具调用列表: (id, name, arguments)
        pending_tool_calls: Vec<(String, String, String)>,
        /// 同一条 SSE 行产生的多个事件缓存（逐条发射）
        pending_events: VecDeque<OpenAiStreamEvent>,
        /// 图片保存目录（base64 图片落盘的项目路径）
        project_path: String,
        /// 已完成的工具调用数量（用于 UsageInfo）
        tool_call_count: u32,
        /// 累积的推理/思考内容（来自 reasoning_content / reasoning 字段）
        reasoning_text: String,
        /// usage 提取/语义/映射扩展点
        profile: Arc<dyn OpenAiCompatProfile>,
        /// 响应头（供 Profile 的 cost/额度提取使用）
        response_headers: reqwest::header::HeaderMap,
        /// usage 累加器（语义由 Profile 决定，D8）
        usage: UsageAccumulator,
        /// 写入 OutputMetadata 的协议标识
        protocol: String,
        /// 写入 OutputMetadata 的厂商名
        provider: String,
        /// 写入 OutputMetadata 的报文协议标识（构造期解析）
        wire: String,
        /// 响应模型名称（从 chunk 顶层 model 字段提取）
        model: String,
        /// 请求时的模型名称（用于 response model 为空时的 fallback）
        request_model: String,
        /// 结束原因（从 Finish 事件提取）
        finish_reason: String,
        /// 请求开始时刻（用于计算端到端 latency）
        state_start_time: std::time::Instant,
        /// 标记流是否已结束
        stream_ended: bool,
        /// finish_reason 已收到，等待流尾（独立 usage 帧 / [DONE] / EOF）
        finish_seen: bool,
        /// 收到 finish_reason 的时刻（drain 超时基准）
        finish_seen_at: Option<std::time::Instant>,
        /// 是否已发射 UsageInfo
        usage_emitted: bool,
        /// 是否已发射 OutputMetadata
        metadata_emitted: bool,
        /// 是否已发射 Done
        done_emitted: bool,
        /// gen_ai.client.operation span
        span: tracing::Span,
        /// 是否已发射首 token 事件
        first_content_emitted: bool,
        /// Langfuse 输出捕获配置
        langfuse_capture_output: bool,
        langfuse_capture_max_chars: usize,
        langfuse_redact_secrets: bool,
        /// 累积的输出文本（用于 langfuse.observation.output）
        accumulated_output: String,
        /// 本轮是否已发射过 TextDelta（用于判断截断时是否需补提示文本）
        had_text_output: bool,
        /// 待发射的截断提示文本（finish_reason='length' 丢弃畸形 tool_call 且无文本时设置）
        pending_hint: Option<String>,
    }

    /// 将累积的工具调用（tool_acc）转移到 pending_tool_calls。
    /// finish_reason='length' 截断的 tool_call arguments 可能是不完整 JSON，
    /// 转移时校验合法性，丢弃畸形的，避免污染会话历史导致后续请求 400。
    fn flush_tool_acc(state: &mut StreamState) {
        if !state.tool_acc.is_empty() {
            let calls: Vec<(String, String, String)> = state
                .tool_acc
                .drain()
                .filter(|(_, (_, _, args))| is_valid_json_args(args))
                .map(|(_, (id, name, args))| (id, name, args))
                .collect();
            state.tool_call_count = calls.len() as u32;
            state.pending_tool_calls = calls.into_iter().rev().collect();
        }
    }

    /// 标记首 token 已到达（幂等，仅首次有效）
    fn emit_first_token(state: &mut StreamState) {
        if !state.first_content_emitted {
            state.first_content_emitted = true;
            tracing::debug!(target: "gen_ai.client.first_token", "first token received");
        }
    }

    /// 流收尾兜底：解析残留 buf 中未以空行结尾的 SSE 行。
    ///
    /// 部分网关的最后一块 data 行缺尾随空行（`\n\n`），若 usage 帧恰为流尾，
    /// 不解析会直接丢弃。解析失败仅记录 debug（流已结束，不再向上报错）。
    fn drain_residual_sse(state: &mut StreamState) {
        if state.buf.is_empty() {
            return;
        }
        let residual = std::mem::take(&mut state.buf);
        for line in residual.lines() {
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            match parse_openai_sse_data_with_profile(
                data,
                state.profile.as_ref(),
                &state.response_headers,
            ) {
                Ok(events) => state.pending_events.extend(events),
                Err(e) => tracing::debug!(
                    error = %e,
                    "OpenAI stream: ignore unparseable residual SSE on stream end"
                ),
            }
        }
    }

    /// finish_reason 后的 drain 超时：异常网关不发 [DONE] 且不关连接时，
    /// 最多等待该时长后收尾（防止流挂起）。
    const DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

    /// 处理单个 OpenAiStreamEvent，返回需要发射的 ChatEvent（仅更新内部状态则返回 None）
    fn handle_stream_event(state: &mut StreamState, event: OpenAiStreamEvent) -> Option<ChatEvent> {
        match event {
            OpenAiStreamEvent::TextDelta(text) => {
                if state.langfuse_capture_output {
                    state.accumulated_output.push_str(&text);
                }
                state.had_text_output = true;
                emit_first_token(state);
                Some(ChatEvent::TextDelta(text))
            }
            OpenAiStreamEvent::ReasoningDelta(text) => {
                state.reasoning_text.push_str(&text);
                // 立即发射 ThinkingBlock 实现流式显示（不等待 text delta）
                let block = serde_json::json!({
                    "type": "thinking",
                    "thinking": state.reasoning_text.clone(),
                });
                emit_first_token(state);
                Some(ChatEvent::ThinkingBlock(block))
            }
            OpenAiStreamEvent::ImageBlock {
                data,
                mime_type,
                remote_url,
            } => {
                emit_first_token(state);
                if let Some(data) = data {
                    // base64 图片：保存到磁盘，失败时发射 ImageError
                    match image_util::save_base64_image(&data, &mime_type, &state.project_path) {
                        Ok(path) => Some(ChatEvent::ImageBlock {
                            path,
                            mime_type,
                            remote_url: None,
                        }),
                        Err(e) => Some(ChatEvent::ImageError {
                            reason: e.to_string(),
                        }),
                    }
                } else {
                    // 远程 URL 图片：不下载，直接透传
                    remote_url.map(|remote_url| ChatEvent::ImageBlock {
                        path: String::new(),
                        mime_type: String::new(),
                        remote_url: Some(remote_url),
                    })
                }
            }
            OpenAiStreamEvent::ToolCallStart { index, id, name } => {
                tracing::debug!(index, %id, %name, "ToolCallStart");
                state.tool_acc.insert(index, (id, name, String::new()));
                None
            }
            OpenAiStreamEvent::ToolCallDelta { index, arguments } => {
                if let Some(entry) = state.tool_acc.get_mut(&index) {
                    entry.2.push_str(&arguments);
                } else {
                    tracing::warn!(
                        index,
                        delta_len = arguments.len(),
                        "ToolCallDelta for unknown tool index (ToolCallStart not received?)"
                    );
                }
                None
            }
            OpenAiStreamEvent::Finish { reason, .. } => {
                if let Some(ref r) = reason {
                    state.finish_reason = r.clone();
                    tracing::debug!(
                        finish_reason = %r,
                        had_text_output = state.had_text_output,
                        reasoning_len = state.reasoning_text.len(),
                        tool_acc_count = state.tool_acc.len(),
                        "OpenAI stream: received finish_reason"
                    );
                    if r == "content_filter" {
                        tracing::warn!("OpenAI response blocked by content filter");
                    }
                    if r == "length" && !state.tool_acc.is_empty() {
                        tracing::warn!(
                            tool_count = state.tool_acc.len(),
                            "finish_reason='length' — tool call arguments likely truncated (max_output_tokens exceeded)"
                        );
                    }
                }
                // 转移 tool_acc（校验丢弃畸形 arguments）
                let had_tool_acc = !state.tool_acc.is_empty();
                flush_tool_acc(state);
                // finish_reason='length' 且丢弃后无 tool_call 且本轮无文本：
                // 补一条提示文本，保证 assistant 消息非空且语义可追踪
                if state.finish_reason == "length"
                    && had_tool_acc
                    && state.pending_tool_calls.is_empty()
                    && !state.had_text_output
                {
                    state.pending_hint = Some(
                        "[tool call truncated due to max_tokens limit, please retry]".to_string(),
                    );
                }
                // finish_reason 到达不立即终止流：OpenAI 风格网关（含
                // CommandCode）的 usage 位于 finish 帧之后的独立
                // `choices: []` 帧，提前终止会丢弃 usage。改为标记
                // finish_seen，等待 [DONE] / EOF / drain 超时（[D] 处）再收尾。
                // 设计依据：docs/design/2026-11-17-visp-design-openai-stream-usage-termination-fix.md
                state.finish_seen = true;
                state.finish_seen_at = Some(std::time::Instant::now());
                None
            }
            OpenAiStreamEvent::Usage {
                input_tokens,
                output_tokens,
                cache_creation_input_tokens,
                cache_read_input_tokens,
                cost,
            } => {
                // 累加语义由 Profile 决定（Cumulative 差分 / Delta 直加）。
                let raw = RawUsage {
                    input_tokens: u64::from(input_tokens),
                    output_tokens: u64::from(output_tokens),
                    cache_creation_input_tokens: u64::from(cache_creation_input_tokens),
                    cache_read_input_tokens: u64::from(cache_read_input_tokens),
                    cost,
                    raw_usage: serde_json::Value::Null,
                };
                // 逐 chunk 上报增量（供 CLI 实时速率显示；最终总量仍以流末
                // UsageInfo 为准，因此调用方不应把它累加进结算统计）
                let delta = state.usage.push(&raw)?;
                Some(ChatEvent::UsageDelta {
                    input_tokens: delta.input_tokens as u32,
                    output_tokens: delta.output_tokens as u32,
                    cache_creation_input_tokens: delta.cache_creation_input_tokens as u32,
                    cache_read_input_tokens: delta.cache_read_input_tokens as u32,
                })
            }
            OpenAiStreamEvent::Skip => None,
            OpenAiStreamEvent::StreamEnd => {
                state.stream_ended = true;
                flush_tool_acc(state);
                None
            }
        }
    }

    let state = StreamState {
        stream: Box::pin(byte_stream),
        buf: String::new(),
        pending_bytes: Vec::new(),
        tool_acc: HashMap::new(),
        pending_tool_calls: Vec::new(),
        pending_events: VecDeque::new(),
        project_path,
        tool_call_count: 0,
        reasoning_text: String::new(),
        profile,
        response_headers,
        usage,
        protocol,
        provider,
        wire,
        model: String::new(),
        request_model,
        finish_reason: String::new(),
        state_start_time: start_time,
        stream_ended: false,
        finish_seen: false,
        finish_seen_at: None,
        usage_emitted: false,
        metadata_emitted: false,
        done_emitted: false,
        span,
        first_content_emitted: false,
        langfuse_capture_output,
        langfuse_capture_max_chars,
        langfuse_redact_secrets,
        accumulated_output: String::new(),
        had_text_output: false,
        pending_hint: None,
    };

    let event_stream = stream::unfold(state, |mut state| {
        let span = state.span.clone();
        async move {
            loop {
                // [A0] 发射缓存的待处理事件（一条 SSE 行可能产生多个事件）
                if let Some(event) = state.pending_events.pop_front() {
                    if let Some(chat_event) = handle_stream_event(&mut state, event) {
                        return Some((Ok(chat_event), state));
                    }
                    continue;
                }

                // [A] 优先处理缓冲区中完整的 SSE 消息（一次一条）
                if let Some(pos) = state.buf.find("\n\n") {
                    let raw = state.buf[..pos].to_string();
                    state.buf = state.buf[pos + 2..].to_string();

                    for line in raw.lines() {
                        if let Some(data) = line.strip_prefix("data: ") {
                            tracing::trace!(
                                target: "visp.sse.openai",
                                data,
                                "raw SSE data line"
                            );
                            // 从 chunk 顶层提取 model 字段
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(data)
                                && let Some(m) = v.get("model").and_then(|m| m.as_str())
                                && !m.is_empty()
                            {
                                state.model = m.to_string();
                            }
                            // 解析为事件列表；多个事件缓存到 pending_events 逐条发射
                            match parse_openai_sse_data_with_profile(
                                data,
                                state.profile.as_ref(),
                                &state.response_headers,
                            ) {
                                Ok(events) => {
                                    state.pending_events.extend(events);
                                }
                                Err(e) => {
                                    return Some((Err(e), state));
                                }
                            }
                        } else if !line.trim().is_empty() {
                            tracing::trace!(?line, "ignored non-data SSE line");
                        }
                    }

                    // 继续处理下一条消息
                    continue;
                }

                // [B] 发射待处理的工具调用
                if let Some((id, name, args)) = state.pending_tool_calls.pop() {
                    emit_first_token(&mut state);
                    tracing::debug!(
                        %name,
                        args_len = args.len(),
                        args_preview = %truncate_for_log(&args, 200),
                        "emitting ToolCall"
                    );
                    return Some((
                        Ok(ChatEvent::ToolCall {
                            id,
                            name,
                            arguments: args,
                        }),
                        state,
                    ));
                }

                // [B'] 发射截断提示文本（finish_reason='length' 丢弃畸形 tool_call 且无文本时）
                if let Some(hint) = state.pending_hint.take() {
                    emit_first_token(&mut state);
                    return Some((Ok(ChatEvent::TextDelta(hint)), state));
                }

                // [C] 处理流结束标记
                if state.stream_ended {
                    if !state.usage_emitted {
                        state.usage_emitted = true;
                        let totals = state.usage.totals();
                        return Some((
                            Ok(ChatEvent::UsageInfo {
                                input_tokens: totals.input_tokens as u32,
                                output_tokens: totals.output_tokens as u32,
                                tool_calls: state.tool_call_count,
                                cache_creation_input_tokens: totals.cache_creation_input_tokens
                                    as u32,
                                cache_read_input_tokens: totals.cache_read_input_tokens as u32,
                                cost: state.usage.cost(),
                                cache_creation_5m_input_tokens: None,
                                cache_creation_1h_input_tokens: None,
                            }),
                            state,
                        ));
                    }
                    if !state.metadata_emitted {
                        state.metadata_emitted = true;
                        let latency = state.state_start_time.elapsed().as_millis() as u64;
                        let finish_reasons = if state.finish_reason.is_empty() {
                            vec![]
                        } else {
                            vec![state.finish_reason.clone()]
                        };

                        // 在 span 上 record usage / model / finish_reasons / cost
                        // Cast u64 → i64: tracing-opentelemetry's Visit impl only handles
                        // record_i64 (not record_u64), so u32/u64 values would fall through
                        // to record_debug and be exported as String("100") instead of I64(100).
                        let totals = state.usage.totals();
                        state
                            .span
                            .record("gen_ai.usage.input_tokens", totals.input_tokens as i64);
                        state
                            .span
                            .record("gen_ai.usage.output_tokens", totals.output_tokens as i64);
                        if let Some(cost) = state.usage.cost() {
                            state.span.record("gen_ai.usage.cost", cost);
                        }
                        // OpenAI 不写 cache 字段
                        if state.finish_reason == "length" {
                            state.span.record("visp.llm.token_limit_hit", true);
                        }
                        let finish_reasons_str =
                            serde_json::to_string(&finish_reasons).unwrap_or_default();
                        state
                            .span
                            .record("gen_ai.response.finish_reasons", &finish_reasons_str);
                        // Fallback to request model if response didn't include one
                        // (some OpenAI-compatible providers don't include "model" in SSE chunks)
                        let effective_model = if state.model.is_empty() {
                            &state.request_model
                        } else {
                            &state.model
                        };
                        state.span.record("gen_ai.response.model", effective_model);

                        // Langfuse generation capture: record output if enabled
                        let raw_output_len = state.accumulated_output.len();
                        if state.langfuse_capture_output && raw_output_len > 0 {
                            let sanitized = visp_core::sanitize::format_langfuse_output(
                                &state.accumulated_output,
                                state.langfuse_capture_max_chars,
                                state.langfuse_redact_secrets,
                            );
                            state.span.record("langfuse.observation.output", &sanitized);
                        }

                        return Some((
                            Ok(ChatEvent::OutputMetadata(visp_core::ProviderMetadata {
                                protocol: state.protocol.clone(),
                                provider: state.provider.clone(),
                                // wire 是构造期属性：透传工厂解析结果。
                                wire: state.wire.clone(),
                                model: effective_model.clone(),
                                finish_reasons,
                                input_tokens: totals.input_tokens as u32,
                                output_tokens: totals.output_tokens as u32,
                                cache_read_input_tokens: if totals.cache_read_input_tokens > 0 {
                                    Some(totals.cache_read_input_tokens as u32)
                                } else {
                                    None
                                },
                                cache_creation_input_tokens: if totals.cache_creation_input_tokens
                                    > 0
                                {
                                    Some(totals.cache_creation_input_tokens as u32)
                                } else {
                                    None
                                },
                                cache_creation_5m_input_tokens: None,
                                cache_creation_1h_input_tokens: None,
                                latency_ms: latency,
                            })),
                            state,
                        ));
                    }
                    if !state.done_emitted {
                        state.done_emitted = true;
                        let totals = state.usage.totals();
                        tracing::debug!(
                            target: "gen_ai.client.completed",
                            input_tokens = totals.input_tokens,
                            output_tokens = totals.output_tokens,
                            model = %state.model,
                            "LLM request completed"
                        );
                        return Some((Ok(ChatEvent::Done), state));
                    }
                    return None;
                }

                // [D] 从底层流读取更多数据
                // finish_reason 后进入 drain 阶段：等待流尾（独立 usage 帧 /
                // [DONE] / EOF），deadline 以 finish_seen_at + DRAIN_TIMEOUT 为准。
                let next = if state.finish_seen {
                    match state.finish_seen_at.map(tokio::time::Instant::from_std) {
                        Some(deadline) => {
                            let deadline = deadline + DRAIN_TIMEOUT;
                            match tokio::time::timeout_at(deadline, state.stream.next()).await {
                                Ok(next) => next,
                                Err(_) => {
                                    tracing::debug!(
                                        model = %state.model,
                                        finish_reason = %state.finish_reason,
                                        elapsed_secs = DRAIN_TIMEOUT.as_secs(),
                                        "OpenAI stream: drain timeout after finish_reason"
                                    );
                                    drain_residual_sse(&mut state);
                                    state.stream_ended = true;
                                    flush_tool_acc(&mut state);
                                    continue;
                                }
                            }
                        }
                        None => state.stream.next().await,
                    }
                } else {
                    state.stream.next().await
                };
                match next {
                    Some(Ok(chunk)) => {
                        state.pending_bytes.extend_from_slice(&chunk);
                        // 只解码完整的 UTF-8 部分，不完整的尾字节留到下一个 chunk
                        let safe_end = match std::str::from_utf8(&state.pending_bytes) {
                            Ok(_) => state.pending_bytes.len(),
                            Err(e) => e.valid_up_to(),
                        };
                        if safe_end > 0 {
                            state.buf.push_str(&String::from_utf8_lossy(
                                &state.pending_bytes[..safe_end],
                            ));
                            state.pending_bytes = state.pending_bytes[safe_end..].to_vec();
                        }
                    }
                    Some(Err(e)) => {
                        // mid-stream 传输错误：保留完整 source 链并归为 Network
                        //（可重试）。reqwest 会把连接中断包装成 Decode("error
                        // decoding response body")，仅凭 e.to_string() 无法定位。
                        tracing::warn!(
                            model = %state.model,
                            error = ?e,
                            "OpenAI stream: byte stream error"
                        );
                        return Some((
                            Err(LlmError::Network(crate::util::reqwest_error_chain(&e))),
                            state,
                        ));
                    }
                    None => {
                        tracing::debug!(
                            model = %state.model,
                            finish_reason = %state.finish_reason,
                            had_text_output = state.had_text_output,
                            reasoning_len = state.reasoning_text.len(),
                            tool_acc_count = state.tool_acc.len(),
                            "OpenAI stream: byte stream ended (None)"
                        );
                        // 流自然结束（EOF 前先解析残留 buf 中的流尾 usage 帧）
                        drain_residual_sse(&mut state);
                        state.stream_ended = true;
                        flush_tool_acc(&mut state);
                    }
                }
            }
        }
        .instrument(span)
    });

    Box::pin(event_stream)
}

/// 检查 base_url 是否已经包含版本路径段（如 /v1, /v3 等）。
/// 如果用户提供了带版本的自定义 base_url（例如火山引擎 Ark 的 /api/plan/v3），
/// 则不重复追加 /v1 前缀。
fn is_versioned_base_url(url: &str) -> bool {
    url.rsplit('/')
        .next()
        .is_some_and(|seg| seg.starts_with('v') && seg[1..].chars().all(|c| c.is_ascii_digit()))
}

/// OpenAI API 提供器
///
/// 基类持有 [`OpenAiCompatProfile`]，厂商差异（usage 参数/提取/语义/映射、
/// reasoning 策略、请求体修正、额外头）全部通过 Profile 扩展点接入。
pub struct OpenAiProvider {
    api_key: String,
    api_url: String,
    client: reqwest::Client,
    /// 厂商差异扩展点（默认 = OpenAI 官方行为）。
    profile: Arc<dyn OpenAiCompatProfile>,
    /// 写入 [`visp_core::ProviderMetadata::protocol`] 的协议标识。
    protocol: String,
    /// 写入 [`visp_core::ProviderMetadata::provider`] 的厂商名（缺省回落 protocol）。
    provider: String,
    /// 写入 [`visp_core::ProviderMetadata::wire`] 的报文协议标识。
    ///
    /// wire 为构造期属性：工厂解析出最终 wire 后注入，流式收尾原样透传，
    /// 不做响应期推断。
    wire: String,
}

impl OpenAiProvider {
    pub fn new(api_key: String, profile: Box<dyn OpenAiCompatProfile>) -> Self {
        Self {
            api_key,
            api_url: "https://api.openai.com".to_string(),
            client: build_client(),
            profile: Arc::from(profile),
            protocol: "openai".to_string(),
            provider: "openai".to_string(),
            wire: "openai".to_string(),
        }
    }

    pub fn with_base_url(
        api_key: String,
        base_url: String,
        profile: Box<dyn OpenAiCompatProfile>,
    ) -> Self {
        Self {
            api_key,
            api_url: base_url,
            client: build_client(),
            profile: Arc::from(profile),
            protocol: "openai".to_string(),
            provider: "openai".to_string(),
            wire: "openai".to_string(),
        }
    }

    /// 指定写入 [`visp_core::ProviderMetadata`] 的 protocol/provider/wire 标签。
    ///
    /// `protocol` 来自 `LlmModelConfig.protocol`；`provider` 来自
    /// `LlmModelConfig.provider`，缺省时回落为 protocol（与配置层一致）；
    /// `wire` 为工厂解析出的最终报文协议。
    pub fn with_provider_metadata(
        mut self,
        protocol: impl Into<String>,
        provider: Option<String>,
        wire: impl Into<String>,
    ) -> Self {
        let protocol = protocol.into();
        self.provider = provider.unwrap_or_else(|| protocol.clone());
        self.protocol = protocol;
        self.wire = wire.into();
        self
    }

    /// 本 provider 将写入 ProviderMetadata 的 `(protocol, provider)`（诊断/测试用）。
    pub fn metadata_labels(&self) -> (&str, &str) {
        (&self.protocol, &self.provider)
    }

    /// 本 provider 将写入 ProviderMetadata 的 `wire`（诊断/测试用）。
    pub fn metadata_wire(&self) -> &str {
        &self.wire
    }

    /// 当前 reasoning 回传策略（只读访问器）。
    pub fn reasoning_policy(&self) -> ReasoningEchoPolicy {
        self.profile.reasoning_echo_policy()
    }

    /// 构建请求头：基础头 + Profile 在**每个请求**返回的额外头（per-session）。
    fn build_request_headers(&self, config: &LlmConfig) -> reqwest::header::HeaderMap {
        let mut headers = build_openai_headers(&self.api_key);
        for (name, value) in self.profile.extra_headers(config) {
            let Ok(name) = reqwest::header::HeaderName::from_bytes(name.as_bytes()) else {
                tracing::warn!(header = %name, "invalid extra header name, skipping");
                continue;
            };
            match reqwest::header::HeaderValue::from_str(&value) {
                Ok(v) => {
                    headers.insert(name, v);
                }
                Err(e) => {
                    tracing::warn!(header = %name, error = %e, "invalid extra header value, skipping");
                }
            }
        }
        headers
    }

    /// 调用文生图 API（/images/generations），返回 ImageBlock 事件流。
    ///
    /// 从 messages 中提取最后一条 user 消息作为 prompt，
    /// 发送非流式请求，将返回的图片 URL 包装为 ChatEvent::ImageBlock。
    async fn image_generate(
        &self,
        messages: &[Message],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        use visp_core::message::Role;

        // 1. 从 messages 提取最后一条 user 消息作为 prompt
        let prompt: String = messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .ok_or_else(|| LlmError::Api {
                status: 400,
                message: "No user message found for image generation prompt".to_string(),
            })?;

        // 2. 构建请求体与 URL（OpenAI 兼容 /images/generations）
        let mut body = serde_json::json!({
            "model": config.model,
            "prompt": prompt,
            "response_format": "url",
        });
        // 从 config.extra 透传可选参数
        for key in &["size", "output_format", "watermark"] {
            if let Some(val) = config.extra.get(*key) {
                body[key] = serde_json::Value::String(val.clone());
            }
        }
        let base = self.api_url.trim_end_matches('/');
        let url = if is_versioned_base_url(base) {
            format!("{base}/images/generations")
        } else {
            format!("{base}/v1/images/generations")
        };

        // 3. 构建请求头
        let headers = self.build_request_headers(config);

        // 6. 发送请求
        tracing::debug!(url = %url, model = %config.model, "image generation request");
        let send_fut = self.client.post(&url).headers(headers).json(&body).send();
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            resp = send_fut => resp.map_err(|e| LlmError::Network(reqwest_error_chain(&e)))?,
        };

        let status = response.status();
        if !status.is_success() {
            let body_text = response.text().await.unwrap_or_default();
            return Err(LlmError::Api {
                status: status.as_u16(),
                message: format!("Image generation API error: {}", body_text),
            });
        }

        // 7. 解析响应 JSON
        let resp_json: serde_json::Value = response.json().await.map_err(|e| LlmError::Api {
            status: 502,
            message: format!("Failed to parse image generation response: {}", e),
        })?;

        let image_url = resp_json
            .get("data")
            .and_then(|d| d.get(0))
            .and_then(|item| item.get("url"))
            .and_then(|u| u.as_str())
            .ok_or_else(|| LlmError::Api {
                status: 502,
                message: format!("No image URL in response: {}", resp_json),
            })?
            .to_string();

        // 8. 构建事件流：ImageBlock + Done
        let events = vec![
            Ok(ChatEvent::ImageBlock {
                path: String::new(),
                mime_type: String::new(),
                remote_url: Some(image_url),
            }),
            Ok(ChatEvent::Done),
        ];

        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        // Provider name from config (falls back to "openai" for backward compat)
        let provider_name = config.provider.as_deref().unwrap_or("openai");
        // 创建 gen_ai.client.operation span
        let lf_cfg = LangfuseSpanConfig::from(config);
        let span = init_span!(
            &lf_cfg,
            config.langfuse_session_id.as_deref().unwrap_or(""),
            config.langfuse_trace_name.as_deref().unwrap_or(""),
            "gen_ai.client.operation",
            gen_ai.system = "openai",
            gen_ai.request.model = %config.model,
            gen_ai.operation.name = "chat",
            gen_ai.provider.name = %provider_name,
            gen_ai.request.max_tokens = config.max_output_tokens as i64,
            gen_ai.request.temperature = config.temperature,
            visp.llm.attempt = 0u64,
            gen_ai.usage.input_tokens = field::Empty,
            gen_ai.usage.output_tokens = field::Empty,
            gen_ai.response.finish_reasons = field::Empty,
            gen_ai.response.model = field::Empty,
            visp.llm.token_limit_hit = field::Empty,
            visp.tools.definitions = field::Empty,
            gen_ai.client.base_url = %self.api_url,
        );

        // 文生图模型：走 /images/generations 端点
        if config.image_generation {
            return self.image_generate(messages, config, cancel).await;
        }

        let base = self.api_url.trim_end_matches('/');
        let url = if is_versioned_base_url(base) {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };
        let mut body =
            build_openai_request_with_profile(messages, tools, config, self.profile.as_ref());
        let headers = self.build_request_headers(config);

        let capture_enabled = config.langfuse_capture_input || config.langfuse_capture_output;
        if capture_enabled {
            span.record("langfuse.observation.type", "generation");
        }
        if config.langfuse_capture_input {
            // Record only the messages array, not the full request body
            let input = body.get("messages").unwrap_or(&body);
            let sanitized = visp_core::sanitize::format_langfuse_input(
                input,
                config.langfuse_capture_max_chars,
                config.langfuse_redact_secrets,
            );
            span.record("langfuse.observation.input", &sanitized);

            // Record tools as a separate attribute
            if let Some(tools_val) = body.get("tools") {
                let tools_str = serde_json::to_string(tools_val).unwrap_or_default();
                let tools_sanitized = visp_core::sanitize::sanitize_and_truncate(
                    &tools_str,
                    config.langfuse_capture_max_chars,
                    config.langfuse_redact_secrets,
                );
                span.record("visp.tools.definitions", &tools_sanitized);
            }
        }

        tracing::debug!(url = %url, model = %config.model, "OpenAI request");
        let start_time = std::time::Instant::now();
        let send_fut = self.client.post(&url).headers(headers).json(&body).send();
        let mut response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            resp = send_fut => resp.map_err(|e| LlmError::Network(reqwest_error_chain(&e)))?,
        };

        let mut status = response.status();
        // 400 reasoning_content 回传一致性错误（如 opencode zen Console Go 的
        // "must be passed back"）：降级重试一次——剥离所有 assistant 消息的
        // reasoning_content 后重发（不再应用 FillMissing）。只允许一次，用局部
        // bool 标记，禁止递归/循环。
        let mut degraded = false;
        if status == reqwest::StatusCode::BAD_REQUEST {
            let body_text = response.text().await.unwrap_or_default();
            if is_reasoning_echo_error(status.as_u16(), &body_text) {
                degraded = true;
                tracing::warn!(
                    model = %config.model,
                    session_id = ?config.session_id,
                    error = %body_text,
                    "400 reasoning_content echo error, retrying once with reasoning_content stripped"
                );
                // 降级请求体：移除所有 assistant 消息的 reasoning_content，其余字段不变
                if let Some(messages) = body.get_mut("messages").and_then(|m| m.as_array_mut()) {
                    strip_reasoning_content(messages);
                }
                let retry_headers = self.build_request_headers(config);
                let send_fut = self
                    .client
                    .post(&url)
                    .headers(retry_headers)
                    .json(&body)
                    .send();
                response = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                    resp = send_fut => resp.map_err(|e| LlmError::Network(reqwest_error_chain(&e)))?,
                };
                status = response.status();
            } else {
                // 非匹配 400：沿用统一错误分支的行为（发 gen_ai.client.error 观测事件 +
                // 同样的错误值），避免因提前 return 丢事件、与改动前行为不一致。
                span.in_scope(|| {
                    tracing::error!(target: "gen_ai.client.error", error_type = "api_error", status = status.as_u16(), degraded, "API error");
                });
                return Err(LlmError::Api {
                    status: status.as_u16(),
                    message: body_text,
                });
            }
        }

        if status.is_success() {
            let response_headers = response.headers().clone();
            let byte_stream = response.bytes_stream();
            // 图片保存目录：优先取 config.extra 的 project_path，缺省用系统临时目录
            let project_path = config
                .extra
                .get("project_path")
                .cloned()
                .unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
            Ok(byte_stream_to_chat_events_with_profile(
                byte_stream,
                start_time,
                span,
                config.model.clone(),
                project_path,
                config.langfuse_capture_output,
                config.langfuse_capture_max_chars,
                config.langfuse_redact_secrets,
                Arc::clone(&self.profile),
                response_headers,
                self.protocol.clone(),
                self.provider.clone(),
                self.wire.clone(),
            ))
        } else if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            span.in_scope(|| {
                tracing::error!(target: "gen_ai.client.error", error_type = "rate_limit", "rate limit exceeded");
            });
            let retry_after = parse_retry_after(response.headers()).unwrap_or(60);
            Err(LlmError::RateLimit {
                retry_after_secs: retry_after,
            })
        } else if status == reqwest::StatusCode::UNAUTHORIZED
            || status == reqwest::StatusCode::FORBIDDEN
        {
            let body_text = response.text().await.unwrap_or_default();
            Err(LlmError::Auth(body_text))
        } else {
            span.in_scope(|| {
                tracing::error!(target: "gen_ai.client.error", error_type = "api_error", status = status.as_u16(), degraded, "API error");
            });
            let body_text = response.text().await.unwrap_or_default();
            Err(LlmError::Api {
                status: status.as_u16(),
                message: body_text,
            })
        }
    }
}

#[cfg(test)]
#[path = "openai_tests.rs"]
mod tests;
