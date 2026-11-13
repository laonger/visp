//! 火山方舟（Volcano Ark / Doubao）Profile。
//!
//! ⚠️ 未实测：依据调研文档实现，行为异常时以实测修正为准。
//! 当前为脚手架：全部扩展点取默认，厂商差异由后续任务按调研文档落地。

use crate::openai::profile::OpenAiCompatProfile;

/// 火山方舟 Profile（当前 = 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct ArkProfile;

impl ArkProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for ArkProfile {}

#[cfg(test)]
#[path = "ark_tests.rs"]
mod tests;
