//! Anthropic 兼容 Provider 的内置 Profile 实现（按厂商/网关）。
//!
//! 每个子类只声明与 [`crate::anthropic::profile::AnthropicCompatProfile`]
//! 默认值的差异；默认行为即 Anthropic 官方行为。

pub mod ark;
pub mod bigmodel;
pub mod deepseek;
pub mod generic;
pub mod kimi;
pub mod official;
pub mod opencode;

pub use ark::ArkProfile;
pub use bigmodel::BigModelProfile;
pub use deepseek::DeepSeekProfile;
pub use generic::GenericProfile;
pub use kimi::KimiProfile;
pub use official::OfficialProfile;
pub use opencode::OpencodeProfile;
