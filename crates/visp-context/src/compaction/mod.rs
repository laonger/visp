//! 上下文压缩（compaction）的纯逻辑。
//!
//! 本模块零 IO、零 LLM 依赖，只负责三件事：
//! - 选择压缩切割点（[`select_cut_point`]）；
//! - 构建摘要模型输入（[`build_summary_input`]）；
//! - 按 checkpoint 折叠出「发送给 LLM 的视图」（[`fold_history`]）；
//! - 渲染摘要 prompt 模板（[`render_summary_prompt`]）。
//!
//! 持久化、模型调用与触发时机都属于上层 crate。

mod cut;
mod fold;
mod summary_input;
mod summary_prompt;
pub mod turn_cut;

pub use cut::{CutPolicy, select_cut_point};
pub use fold::{FoldView, fold_history, fold_history_with_turn};
pub use summary_input::{SummaryInput, build_summary_input, build_turn_summary_input};
pub use summary_prompt::{CompactionError, SummaryPrompt, render_summary_prompt};
pub use turn_cut::{TurnCutPolicy, select_turn_cut_point};
// 回合内压缩类型由 `visp-core` 定义，此处透传以保持既有 re-export 习惯。
pub use visp_core::compaction::{
    InTurnCompactor, InTurnPolicy, TurnFold, TurnFoldState, TurnSummary, TurnSummaryRequest,
};

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod cut_tests;
#[cfg(test)]
mod fold_tests;
#[cfg(test)]
mod summary_input_tests;
#[cfg(test)]
mod summary_prompt_tests;
#[cfg(test)]
mod turn_cut_tests;
#[cfg(test)]
mod turn_summary_input_tests;
