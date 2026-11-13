//! OpenAI 兼容 Provider 的内置 Profile 实现（按厂商/网关）。
//!
//! 每个子类只声明与 [`crate::openai::profile::OpenAiCompatProfile`] 默认值
//! 的差异；默认行为即 OpenAI 官方行为。

pub mod generic;
pub mod openai_official;

pub use generic::GenericProfile;
pub use openai_official::OpenAiOfficialProfile;
