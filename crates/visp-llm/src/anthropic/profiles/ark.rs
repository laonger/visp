//! 火山方舟（Volcengine Ark / Doubao）Profile。
//!
//! 行为与 Anthropic 官方一致：`InMessages` 策略在 system 尾条与 tools
//! 最后一个定义注入 `cache_control`。
//!
//! 端点：`https://ark.cn-beijing.volces.com/api/v3/messages` **已实测确认**
//! （返回 401 而非 404，路由存在）。基类按 URL 末段是否形如 `vN` 决定
//! 拼接 `/messages` 还是 `/v1/messages`，故默认 base_url 取到 `/api/v3`。
//!
//! ⚠️ usage/缓存明细字段依据调研文档实现、未实测，异常时以实测修正为准
//! （`docs/learn/anthropic-compat-vendors.md` §2）。

use crate::anthropic::profile::{AnthropicCompatProfile, CacheMarkerStrategy};

/// 火山方舟 Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct ArkProfile;

impl ArkProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for ArkProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://ark.cn-beijing.volces.com/api/v3")
    }

    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::InMessages
    }
}
