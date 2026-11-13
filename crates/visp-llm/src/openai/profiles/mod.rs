//! OpenAI 兼容 Provider 的内置 Profile 实现（按厂商/网关）。
//!
//! 每个子类只声明与 [`crate::openai::profile::OpenAiCompatProfile`] 默认值
//! 的差异；默认行为即 OpenAI 官方行为。

pub mod ark;
pub mod dashscope;
pub mod deepseek;
pub mod generic;
pub mod kimi;
pub mod openai_official;

pub use ark::ArkProfile;
pub use dashscope::DashScopeProfile;
pub use deepseek::DeepSeekProfile;
pub use generic::GenericProfile;
pub use kimi::KimiProfile;
pub use openai_official::OpenAiOfficialProfile;
