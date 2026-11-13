//! OpenAI 官方行为 Profile：全部扩展点使用默认实现。

use crate::openai::profile::OpenAiCompatProfile;

/// OpenAI 官方 API 的 Profile（= 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiOfficialProfile;

impl OpenAiOfficialProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for OpenAiOfficialProfile {}

#[cfg(test)]
#[path = "openai_official_tests.rs"]
mod tests;
