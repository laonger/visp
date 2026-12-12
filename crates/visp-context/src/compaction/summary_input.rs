//! 摘要模型输入构建（实现已上移至 `visp_core`）。
//!
//! agent loop 在 core 内组装回合段摘要输入，故实现放在
//! `visp_core::compaction::summary_input`；此处保留同名 re-export 以维持
//! `visp_context::compaction::{SummaryInput, build_summary_input, build_turn_summary_input}`
//! 的既有路径。

pub use visp_core::compaction::summary_input::{
    SummaryInput, build_summary_input, build_turn_summary_input,
};
