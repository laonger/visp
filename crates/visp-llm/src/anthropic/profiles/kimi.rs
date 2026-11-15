//! Kimi（Moonshot）Profile。
//!
//! 端点：base_url `https://api.moonshot.cn/anthropic`，完整路径
//! `/anthropic/v1/messages`（实测 401，路由存在）。
//!
//! 缓存差异：Kimi 忽略消息体内的 `cache_control`，只在请求体**顶层**
//! 识别缓存标记，故采用 `TopLevelOnly` 策略（system/tools 内不注入，
//! 顶层注入 `{"type":"ephemeral"}`）。
//!
//! TTL 档位：默认走 **5m 档**（usage 明细字段 `ephemeral_5m_input_tokens`）；
//! **1h 档需额外 beta header**，本期暂未启用（待独立配置项落地后经
//! `extra_headers` 开启）。
//!
//! 调研依据：`docs/learn/anthropic-compat-vendors.md` §8。

use crate::anthropic::profile::{AnthropicCompatProfile, CacheMarkerStrategy};

/// Kimi Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct KimiProfile;

impl KimiProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for KimiProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://api.moonshot.cn/anthropic")
    }

    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::TopLevelOnly
    }
}
