//! Kimi（Moonshot）Profile。
//!
//! ⚠️ 未实测：依据调研文档实现，行为异常时以实测修正为准。
//! 当前为脚手架：全部扩展点取默认，厂商差异由后续任务按调研文档落地。

use crate::openai::profile::OpenAiCompatProfile;

/// Kimi Profile（当前 = 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct KimiProfile;

impl KimiProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for KimiProfile {}

#[cfg(test)]
#[path = "kimi_tests.rs"]
mod tests;
