//! 未知网关兜底 Profile。
//!
//! 行为与 [`super::openai_official::OpenAiOfficialProfile`] 完全一致；
//! 独立类型保留语义位置，便于后续按需覆盖而无需改动调用方。

use crate::openai::profile::OpenAiCompatProfile;

/// 未知 OpenAI 兼容网关的兜底 Profile（= 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct GenericProfile;

impl GenericProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for GenericProfile {}

#[cfg(test)]
#[path = "generic_tests.rs"]
mod tests;
