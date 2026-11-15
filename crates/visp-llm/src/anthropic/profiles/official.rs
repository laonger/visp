//! 官方 Anthropic Profile（= 全部默认扩展点，即现状行为）。

use crate::anthropic::profile::AnthropicCompatProfile;

/// 官方 Anthropic 端点 Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct OfficialProfile;

impl OfficialProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for OfficialProfile {}
