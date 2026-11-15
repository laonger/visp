//! 未知网关兜底 Profile。
//!
//! 行为与 [`super::official::OfficialProfile`] 完全一致；独立类型保留语义
//! 位置，便于后续按需覆盖而无需改动调用方。

use crate::anthropic::profile::AnthropicCompatProfile;

/// 未知 Anthropic 兼容网关的兜底 Profile（= 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct GenericProfile;

impl GenericProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for GenericProfile {}
