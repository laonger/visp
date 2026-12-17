//! Opencode Zen Profile（`opencode` / `opencode-go` 双协议）。
//!
//! opencode zen 网关（https://opencode.ai/zen/）是 OpenAI 兼容 API，
//! 复用 [`crate::openai::OpenAiProvider`] 的完整实现（SSE 解析、
//! reasoning_content、tool_calls、finish_reason 容错）。厂商差异由
//! [`OpencodeProfile`] 声明：
//!
//! - 请求不携带 usage 参数（`usage_request_options = None`，避免严格网关 400）；
//! - 流式 usage 形态不稳定，声明 Cumulative 差分语义以兼容两种形态
//!   （仅末帧单值 / 每帧快照，差分收敛于末帧）；
//! - reasoning 回传 `FillMissing`（thinking 模式下历史 reasoning_content 须一致）；
//! - cost 位于帧顶层（数字或字符串），流末尾单值；
//! - 每请求注入 `x-opencode-session` 头（来自 per-session `LlmConfig.session_id`）；
//! - 双协议默认端点：`opencode` → [`DEFAULT_BASE_URL`]，
//!   `opencode-go` → [`GO_DEFAULT_BASE_URL`]。
//!
//! models.dev 上 OpenCode Zen 有两个通道：主通道 `opencode`
//! （https://opencode.ai/zen/v1）与 Go 通道 `opencode-go`
//! （https://opencode.ai/zen/go/v1），两者都是 OpenAI 兼容 API、共用
//! OPENCODE_API_KEY，行为完全一致。
//!
//! 按 D4 两个 protocol 合并到同一个 [`OpencodeProfile`]："opencode-go" 只是
//! 默认 base_url 不同的协议字符串。
//!
//! 已知差异：网关 usage 形态不稳定——有时仅末帧携带单值（符合 OpenAI 规范）；
//! 有时每帧附带快照式 usage（`prompt_tokens` 恒定、`completion_tokens` 流内
//! 累计）。Profile 声明 `Cumulative` 差分语义，对两种形态都收敛正确；若声明
//! `Delta`，遇快照形态会逐帧累加导致总量膨胀 chunk 数倍。
//!
//! Provider 由工厂直接构造 [`crate::openai::OpenAiProvider`] + 本 Profile，
//! 不再保留薄包装文件。

use serde_json::Value;

use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::{ExtraHeaders, OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::UsageSemantics;

/// `opencode` 协议默认 base_url（主通道）。
///
/// 结尾非版本段（vN），[`crate::openai::OpenAiProvider`] 会自动拼接
/// `/v1/chat/completions`，最终请求 `https://opencode.ai/zen/v1/chat/completions`。
pub const DEFAULT_BASE_URL: &str = "https://opencode.ai/zen/";

/// `opencode-go` 协议默认 base_url（Go 通道，已含版本段）。
///
/// 最终请求 `https://opencode.ai/zen/go/v1/chat/completions`。
pub const GO_DEFAULT_BASE_URL: &str = "https://opencode.ai/zen/go/v1";

/// opencode zen 网关的厂商差异 Profile。
///
/// 两个 protocol（`opencode` / `opencode-go`）行为完全一致，仅默认 base_url
/// 不同；按 D4/D12 由构造方通过 [`OpencodeProfile::for_protocol`] 选择端点，
/// 也可用 [`OpencodeProfile::new`] 显式指定。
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

    /// 网关 usage 形态不稳定，实测观察到两种形态：仅末帧单值（OpenAI 标准）
    /// 与每帧快照（prompt 恒定、completion 流内累计）。Cumulative 差分语义对
    /// 两者都收敛正确；Delta 遇快照形态会逐帧累加导致总量膨胀 chunk 数倍。
    fn usage_semantics(&self) -> UsageSemantics {
        UsageSemantics::Cumulative
    }

    /// opencode zen 在 thinking 模式下要求历史 assistant 消息的
    /// reasoning_content 保持一致，否则间歇性 400。
    fn reasoning_echo_policy(&self) -> ReasoningEchoPolicy {
        ReasoningEchoPolicy::FillMissing
    }

    /// cost 由网关放在帧顶层（Opencode 非标准帧，字符串或数字）；
    /// `usage.cost` 作为上游透传形态的兼容回退。
    ///
    /// TODO(visp): opencode zen 会在响应头返回剩余额度信息
    /// （x-opencode-allowance），当前未解析。待额度消费端（展示/告警）有
    /// 真实需求时，在 `extract_cost` 旁增加响应头额度提取（见设计文档
    /// D10 扩展项）。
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
    fn extra_headers(&self, config: &visp_config::LlmConfig) -> ExtraHeaders {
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

#[cfg(test)]
#[path = "opencode_tests.rs"]
mod tests;
