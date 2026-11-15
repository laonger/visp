//! Anthropic 兼容 Provider 的内置 Profile 实现（按厂商/网关）。
//!
//! 每个子类只声明与 [`crate::anthropic::profile::AnthropicCompatProfile`]
//! 默认值的差异；默认行为即 Anthropic 官方行为。

pub mod generic;
pub mod official;

pub use generic::GenericProfile;
pub use official::OfficialProfile;
