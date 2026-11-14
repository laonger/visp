//! BigModel（智谱 AI / GLM）LLM 提供器与 Profile。
//!
//! 智谱 bigmodel 的 API 是 OpenAI 兼容的（base_url 指向
//! https://open.bigmodel.cn/api/paas/v4），复用 `OpenAiProvider` 的完整实现
//! （SSE 解析、reasoning_content、tool_calls、finish_reason 容错）。
//!
//! 厂商差异（设计文档 §3.3、计划步骤 3e）：
//! - `usage_request_options = None`：GLM 流式 usage 无需 opt-in 必定上报
//!   （挂在带 `finish_reason` 的尾 chunk 上），且严格网关对多余参数可能 400；
//! - temperature 范围 [0.0, 1.0]（OpenAI 是 0~2）：在请求体构建末尾
//!   `adjust_request_body()` 中 clamp（D15），不再包装 `chat_stream` 克隆
//!   config 做修正。
//!
//! usage 提取沿用默认实现：默认 `extract_chunk_usage` 已兼容 GLM 的形态 B
//! （尾内容 chunk 挂 usage），并原样填充 `raw_usage`；cache 字段由
//! `map_cache_fields` 从 `prompt_tokens_details.cached_tokens` 映射。

use async_trait::async_trait;
use futures::Stream;
use serde_json::Value;
use std::pin::Pin;

use visp_config::LlmConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use crate::openai::OpenAiProvider;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};

/// 智谱 bigmodel 默认 base_url。
pub const DEFAULT_BASE_URL: &str = "https://open.bigmodel.cn/api/paas/v4";

/// 智谱 temperature 范围 [0.0, 1.0]（OpenAI 是 0~2），clamp 到合法范围。
fn clamp_temperature(t: f64) -> f64 {
    t.clamp(0.0, 1.0)
}

/// 智谱 GLM Profile：只声明与 OpenAI 官方默认行为的差异。
#[derive(Debug, Default, Clone, Copy)]
pub struct BigModelProfile;

impl BigModelProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for BigModelProfile {
    fn usage_request_options(&self) -> UsageRequestOptions {
        // GLM 无需 stream_options 也会在尾 chunk 上报 usage；
        // 不携带以避免严格网关 400（D9）。
        UsageRequestOptions::None
    }

    fn adjust_request_body(&self, body: &mut Value) {
        // 厂商强制修正（D15）：在 extra 透传完成后作用于构建好的 body。
        if let Some(temperature) = body.get("temperature").and_then(Value::as_f64) {
            body["temperature"] = serde_json::json!(clamp_temperature(temperature));
        }
    }
}

/// BigModel（智谱 AI）LLM 提供器。
///
/// 薄包装：构造基类并注入 [`BigModelProfile`]，公开类型名与工厂注册保持不变。
pub struct BigModelProvider {
    openai: OpenAiProvider,
}

impl BigModelProvider {
    /// base_url 为 None 时使用智谱默认端点。
    pub fn new(api_key: String, base_url: Option<String>) -> Self {
        let base = base_url.unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Self {
            openai: OpenAiProvider::with_base_url(api_key, base, Box::new(BigModelProfile::new()))
                .with_provider_metadata("bigmodel", None, "openai"),
        }
    }

    /// 指定写入 `ProviderMetadata` 的 protocol/provider/wire（工厂按配置注入）。
    pub fn with_provider_metadata(
        mut self,
        protocol: &str,
        provider: Option<String>,
        wire: &str,
    ) -> Self {
        self.openai = self.openai.with_provider_metadata(protocol, provider, wire);
        self
    }
}

#[async_trait]
impl LlmProvider for BigModelProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        // temperature clamp 已在基类请求构建的 Profile 钩子中完成。
        self.openai
            .chat_stream(messages, tools, config, cancel)
            .await
    }
}

#[cfg(test)]
#[path = "bigmodel_tests.rs"]
mod tests;
