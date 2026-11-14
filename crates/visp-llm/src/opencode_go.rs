//! OpenCode Go LLM 提供器（protocol = "opencode-go"）。
//!
//! models.dev 上 OpenCode Zen 有两个通道：主通道 `opencode`
//! （https://opencode.ai/zen/v1）与 Go 通道 `opencode-go`
//! （https://opencode.ai/zen/go/v1），两者都是 OpenAI 兼容 API、共用
//! OPENCODE_API_KEY，行为完全一致。
//!
//! 按 D4 两个 protocol 合并到同一个 [`crate::opencode::OpencodeProfile`]：
//! "opencode-go" 只是默认 base_url 不同的协议字符串。本文件保留
//! `OpencodeGoProvider` 薄包装与 `OpencodeGoProfile` 类型别名，
//! 使工厂注册与公开类型名不变。

use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;

use visp_config::LlmConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use crate::openai::OpenAiProvider;
use crate::openai::profile::OpenAiCompatProfile;

/// opencode Go 通道默认 base_url（models.dev: opencode-go.api）。
///
/// 已含版本段（v1），[`OpenAiProvider`] 直接拼接 `/chat/completions`。
pub const DEFAULT_BASE_URL: &str = crate::opencode::GO_DEFAULT_BASE_URL;

/// Go 通道 Profile：与主通道行为完全一致，仅默认端点不同。
///
/// 类型别名确保两个 protocol 永远不会出现行为漂移；端点差异由
/// [`crate::opencode::OpencodeProfile::for_protocol`] /
/// [`crate::opencode::OpencodeProfile::new`] 表达。
pub type OpencodeGoProfile = crate::opencode::OpencodeProfile;

/// OpenCode Go LLM 提供器（薄包装：基类 + Go 端点 Profile）。
pub struct OpencodeGoProvider {
    openai: OpenAiProvider,
}

impl OpencodeGoProvider {
    /// base_url 为 None 时使用 opencode Go 通道默认端点。
    pub fn new(api_key: String, base_url: Option<String>) -> Self {
        let profile = OpencodeGoProfile::for_protocol("opencode-go");
        let base = base_url.unwrap_or_else(|| {
            profile
                .default_base_url()
                .unwrap_or(DEFAULT_BASE_URL)
                .to_string()
        });
        Self {
            openai: OpenAiProvider::with_base_url(api_key, base, Box::new(profile))
                .with_provider_metadata("opencode-go", None, "openai"),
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
impl LlmProvider for OpencodeGoProvider {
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
#[path = "opencode_go_tests.rs"]
mod tests;
