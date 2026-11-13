//! DashScope（阿里云百炼）OpenAI 兼容 Profile。
//!
//! 全部扩展点取默认（= OpenAI 官方行为）；独立类型保留语义位置，
//! 便于后续按需覆盖而无需改动 [`crate::aliyun::AliyunProvider`]。

use crate::openai::profile::OpenAiCompatProfile;

/// DashScope OpenAI 兼容端点 Profile（= 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct DashScopeProfile;

impl DashScopeProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for DashScopeProfile {}

#[cfg(test)]
#[path = "dashscope_tests.rs"]
mod tests;
