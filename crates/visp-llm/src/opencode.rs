//! Opencode Zen LLM 提供器。
//!
//! opencode zen 网关（https://opencode.ai/zen/）是 OpenAI 兼容 API，
//! 复用 [`OpenAiProvider`] 的完整实现（SSE 解析、reasoning_content、
//! tool_calls、finish_reason 容错）。厂商差异由 [`OpencodeProfile`] 声明：
//!
//! - 请求不携带 usage 参数（`usage_request_options = None`，避免严格网关 400）；
//! - 每个流式 chunk 携带自身增量 usage（`usage_semantics = Delta`，直接累加）；
//! - reasoning 回传 `FillMissing`（thinking 模式下历史 reasoning_content 须一致）；
//! - cost 位于帧顶层（数字或字符串），流末尾单值；
//! - 每请求注入 `x-opencode-session` 头（来自 per-session `LlmConfig.session_id`）；
//! - 双协议默认端点：`opencode` → [`DEFAULT_BASE_URL`]，
//!   `opencode-go` → [`GO_DEFAULT_BASE_URL`]（见 `opencode_go.rs`）。
//!
//! 已知差异：网关在每个流式 chunk 都附带增量 usage 对象（违反 OpenAI 官方
//! 约定），`openai.rs` 的解析层已兼容该行为，Profile 只声明累加语义。

use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;

use serde_json::Value;
use visp_config::LlmConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use crate::openai::profile::{ExtraHeaders, OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::UsageSemantics;
use crate::openai::{OpenAiProvider, ReasoningEchoPolicy};

/// `opencode` 协议默认 base_url（主通道）。
///
/// 结尾非版本段（vN），[`OpenAiProvider`] 会自动拼接 `/v1/chat/completions`，
/// 最终请求 `https://opencode.ai/zen/v1/chat/completions`。
pub const DEFAULT_BASE_URL: &str = "https://opencode.ai/zen/";

/// `opencode-go` 协议默认 base_url（Go 通道，已含版本段）。
///
/// 最终请求 `https://opencode.ai/zen/go/v1/chat/completions`。
pub const GO_DEFAULT_BASE_URL: &str = "https://opencode.ai/zen/go/v1";

/// opencode zen 网关的厂商差异 Profile。
///
/// 两个 protocol（`opencode` / `opencode-go`）行为完全一致，仅默认 base_url
/// 不同；按 D4/D12 由构造方通过 [`OpencodeProfile::for_protocol`] 选择端点，
/// 也可用 [`OpencodeProfile::new`] 显式指定（`opencode_go.rs` 复用本类型）。
#[derive(Debug, Clone, Copy)]
pub struct OpencodeProfile {
    default_base_url: &'static str,
}

impl OpencodeProfile {
    /// 使用指定默认端点构造。
    pub const fn new(default_base_url: &'static str) -> Self {
        Self { default_base_url }
    }

    /// 按 protocol 字符串选择默认端点（D4/D12）。
    ///
    /// 工厂只注册 `opencode` / `opencode-go`；未知字符串回落主通道。
    pub fn for_protocol(protocol: &str) -> Self {
        match protocol {
            "opencode-go" => Self::new(GO_DEFAULT_BASE_URL),
            _ => Self::new(DEFAULT_BASE_URL),
        }
    }
}

impl OpenAiCompatProfile for OpencodeProfile {
    /// opencode zen 不携带任何 usage 参数（严格网关会 400）。
    fn usage_request_options(&self) -> UsageRequestOptions {
        UsageRequestOptions::None
    }

    /// 每个 chunk 的 usage 是该 chunk 自身的增量，直接累加。
    fn usage_semantics(&self) -> UsageSemantics {
        UsageSemantics::Delta
    }

    /// opencode zen 在 thinking 模式下要求历史 assistant 消息的
    /// reasoning_content 保持一致，否则间歇性 400。
    fn reasoning_echo_policy(&self) -> ReasoningEchoPolicy {
        ReasoningEchoPolicy::FillMissing
    }

    /// cost 由网关放在帧顶层（Opencode 非标准帧，字符串或数字）；
    /// `usage.cost` 作为上游透传形态的兼容回退。
    /// `opencode.allowance` 响应头为后续扩展项（见构造函数 TODO）。
    fn extract_cost(
        &self,
        chunk: &Value,
        _response_headers: &reqwest::header::HeaderMap,
    ) -> Option<f64> {
        parse_cost_value(chunk.get("cost")).or_else(|| {
            chunk
                .get("usage")
                .filter(|u| !u.is_null())
                .and_then(|usage| parse_cost_value(usage.get("cost")))
        })
    }

    /// 每个请求解析 per-session `session_id`；缺失时跳过该头。
    fn extra_headers(&self, config: &LlmConfig) -> ExtraHeaders {
        config
            .session_id
            .as_ref()
            .map(|sid| vec![("x-opencode-session".to_string(), sid.clone())])
            .unwrap_or_default()
    }

    fn default_base_url(&self) -> Option<&'static str> {
        Some(self.default_base_url)
    }
}

/// 解析 cost：接受 JSON 数字或字符串数字（opencode zen 用字符串）。
fn parse_cost_value(v: Option<&Value>) -> Option<f64> {
    let parsed = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    parsed.is_finite().then_some(parsed)
}

/// Opencode Zen LLM 提供器（薄包装：基类 + [`OpencodeProfile`]）。
pub struct OpencodeProvider {
    openai: OpenAiProvider,
}

impl OpencodeProvider {
    /// base_url 为 None 时使用 `opencode` 协议默认端点。
    pub fn new(api_key: String, base_url: Option<String>) -> Self {
        let profile = OpencodeProfile::for_protocol("opencode");
        let base = base_url.unwrap_or_else(|| {
            profile
                .default_base_url()
                .unwrap_or(DEFAULT_BASE_URL)
                .to_string()
        });
        Self {
            openai: OpenAiProvider::with_base_url(api_key, base, Box::new(profile))
                .with_provider_metadata("opencode", None, "openai"),
        }
        // TODO(visp): opencode zen 会在响应头返回剩余额度信息
        // （x-opencode-allowance），当前未解析。待额度消费端
        // （展示/告警）有真实需求时，在 opencode profile 的
        // extract_cost 旁增加响应头额度提取（见设计文档 D10 扩展项）。
    }

    /// 指定写入 `ProviderMetadata` 的 protocol/provider/wire（工厂按配置注入）。
    ///
    /// `OpencodeProvider` 同时服务 `opencode` 与 `opencode-go` 两个
    /// protocol 字符串（自定义 base_url 时），故 protocol 由调用方传入。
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
