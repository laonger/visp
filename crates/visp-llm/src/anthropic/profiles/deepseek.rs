//! DeepSeek Profile。
//!
//! 端点：base_url `https://api.deepseek.com/anthropic`，完整路径
//! `/anthropic/v1/messages`（实测 401，路由存在）。
//!
//! 缓存差异：DeepSeek 官方文档明示**不支持 `cache_control`**，请求体携带
//! 该字段会返回 400；其上下文缓存为全自动（命中信息只体现在 usage 的
//! `cache_read_input_tokens`，`cache_creation_input_tokens` 恒 0）。
//! 故本 Profile 使用 `None` 策略，产物中不出现任何 `cache_control`。
//!
//! 调研依据：`docs/learn/anthropic-compat-vendors.md` §6。

use crate::anthropic::profile::{AnthropicCompatProfile, CacheMarkerStrategy};

/// DeepSeek Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct DeepSeekProfile;

impl DeepSeekProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for DeepSeekProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://api.deepseek.com/anthropic")
    }

    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::None
    }
}
