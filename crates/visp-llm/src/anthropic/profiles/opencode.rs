//! opencode zen 网关 Profile。
//!
//! 端点：`https://opencode.ai/zen/v1/messages`（实测 401，路由存在）。
//! 网关按上游透传，缓存标记与 Anthropic 官方语义一致，故使用
//! `InMessages`。
//!
//! 会话头：网关建议携带 `x-opencode-session`（值为 `LlmConfig.session_id`）
//! 用于服务端优化，但**需求与头名尚未实证**。实证后经 `extra_headers`
//! 启用（该方法是唯一能拿到 per-session 配置的扩展点），无需改动本策略。
//!
//! 调研依据：`docs/learn/anthropic-compat-vendors.md` §4。

use crate::anthropic::profile::{AnthropicCompatProfile, CacheMarkerStrategy};

/// opencode zen Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct OpencodeProfile;

impl OpencodeProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for OpencodeProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://opencode.ai/zen")
    }

    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::InMessages
    }
}
