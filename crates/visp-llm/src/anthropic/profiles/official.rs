//! 官方 Anthropic Profile（除默认端点外 = 全部默认扩展点，即现状行为）。
//!
//! 默认端点声明在 Profile 上，供工厂的 base_url 三级解析复用；基类
//! `AnthropicProvider::new()` 内的硬编码默认保持不变（构造路径不变）。

use crate::anthropic::profile::AnthropicCompatProfile;

/// 官方 Anthropic 端点 Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct OfficialProfile;

impl OfficialProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for OfficialProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://api.anthropic.com")
    }
}
