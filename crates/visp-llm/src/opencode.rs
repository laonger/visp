//! Opencode Zen LLM 提供器。
//!
//! opencode zen 网关（https://opencode.ai/zen/go/）是 OpenAI 兼容 API，
//! 复用 OpenAiProvider 的完整实现（SSE 解析、reasoning_content、tool_calls、
//! finish_reason 容错）。已知差异：网关在每个流式 chunk 都附带增量 usage
//! 对象（违反 OpenAI 官方约定），openai.rs 的解析层已兼容该行为。

use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;

use visp_config::LlmConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use crate::openai::profile::{ExtraHeaders, OpenAiCompatProfile};
use crate::openai::{OpenAiProvider, ReasoningEchoPolicy};

/// opencode zen 默认 base_url。
/// 结尾非版本段（vN），OpenAiProvider 会自动拼接 `/v1/chat/completions`。
pub const DEFAULT_BASE_URL: &str = "https://opencode.ai/zen/go/";

/// 临时兼容 Profile：保留重构前的 opencode 行为（FillMissing + 会话头）。
///
/// 完整 opencode Profile（Delta 语义 / None usage 参数 / cost 覆盖）在步骤 3
/// 落地；本结构确保基类删除 `{session}` 占位符后行为不回归。
pub(crate) struct OpencodeCompatProfile;

impl OpenAiCompatProfile for OpencodeCompatProfile {
    fn reasoning_echo_policy(&self) -> ReasoningEchoPolicy {
        ReasoningEchoPolicy::FillMissing
    }

    fn extra_headers(&self, config: &LlmConfig) -> ExtraHeaders {
        config
            .session_id
            .as_ref()
            .map(|sid| vec![("x-opencode-session".to_string(), sid.clone())])
            .unwrap_or_default()
    }
}

/// Opencode Zen LLM 提供器。
pub struct OpencodeProvider {
    openai: OpenAiProvider,
}

impl OpencodeProvider {
    /// base_url 为 None 时使用 opencode zen 默认端点。
    pub fn new(api_key: String, base_url: Option<String>) -> Self {
        let base = base_url.unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Self {
            openai: OpenAiProvider::with_base_url(api_key, base, Box::new(OpencodeCompatProfile))
                .with_provider_metadata("opencode", None),
        }
        // TODO(visp): opencode zen 会在响应头返回剩余额度信息
        // （x-opencode-allowance），当前未解析。待额度消费端
        // （展示/告警）有真实需求时，在 opencode profile 的
        // extract_cost 旁增加响应头额度提取（见设计文档 D10 扩展项）。
    }

    /// 指定写入 `ProviderMetadata` 的 protocol/provider（工厂按配置注入）。
    ///
    /// `OpencodeProvider` 同时服务 `opencode` 与 `opencode-go` 两个
    /// protocol 字符串，故 protocol 由调用方传入。
    pub fn with_provider_metadata(mut self, protocol: &str, provider: Option<String>) -> Self {
        self.openai = self.openai.with_provider_metadata(protocol, provider);
        self
    }
}

#[async_trait]
impl LlmProvider for OpencodeProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        self.openai
            .chat_stream(messages, tools, config, cancel)
            .await
    }
}

#[cfg(test)]
#[path = "opencode_tests.rs"]
mod tests;
