use serde::{Deserialize, Serialize};

/// LLM provider 返回的响应元数据。
///
/// 包含模型名称、结束原因、token 用量及端到端延迟等信息。
/// 序列化为 JSON 后存入 `Message.provider_metadata` 字段。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProviderMetadata {
    /// 协议标识（如 `"anthropic"` / `"openai"` / `"bigmodel"`）
    ///
    /// `#[serde(default)]` 保证旧消息（无此字段）反序列化为空串。
    #[serde(default)]
    pub protocol: String,
    /// 厂商名称（来自配置的 provider 字段，缺省时回落为 protocol）
    ///
    /// `#[serde(default)]` 保证旧消息（无此字段）反序列化为空串。
    #[serde(default)]
    pub provider: String,
    /// 实际使用的报文协议（如 `"openai"` / `"anthropic"`）
    ///
    /// wire 为构造期属性：工厂解析出最终 wire 后与 protocol/provider
    /// 同路径传入 provider 构造，响应处理时透传写入，不做响应期推断。
    /// `#[serde(default)]` 保证旧消息（无此字段）或未挂载该字段的
    /// provider（Anthropic 侧随后续改造挂载）反序列化为空串。
    #[serde(default)]
    pub wire: String,
    /// 实际响应的模型名称（如 `"claude-sonnet-4-20250514"`）
    pub model: String,
    /// 结束原因列表（Anthropic 使用 `stop_reason` → `["end_turn"]`；
    /// OpenAI 使用 `finish_reason` → `["stop"]`，统一为 Vec）
    pub finish_reasons: Vec<String>,
    /// 输入 token 数
    pub input_tokens: u32,
    /// 输出 token 数
    pub output_tokens: u32,
    /// 缓存命中的输入 token 数（Anthropic prompt caching）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<u32>,
    /// 缓存创建的输入 token 数（Anthropic prompt caching）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_tokens: Option<u32>,
    /// 缓存创建 5 分钟档明细（Anthropic 兼容厂商的
    /// `cache_creation.ephemeral_5m_input_tokens` 对象形态明细；数值形态厂商为 None。
    /// 不参与聚合，聚合值仍由 `cache_creation_input_tokens` 承载）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_5m_input_tokens: Option<u32>,
    /// 缓存创建 1 小时档明细（Anthropic 兼容厂商的
    /// `cache_creation.ephemeral_1h_input_tokens` 对象形态明细；数值形态厂商为 None。
    /// 不参与聚合，聚合值仍由 `cache_creation_input_tokens` 承载）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_1h_input_tokens: Option<u32>,
    /// 端到端延迟（毫秒），从请求发出到响应完全接收
    pub latency_ms: u64,
}

#[cfg(test)]
#[path = "provider_metadata_tests.rs"]
mod tests;
