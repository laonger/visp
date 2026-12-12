//! checkpoint 感知的历史折叠视图（re-export）。
//!
//! 实现已下沉到 `visp_core::compaction`：装配点在 core 的 agent loop 内，
//! 而 `visp-context` 依赖 `visp-core`，反向依赖不被允许。此处保留同名路径
//! 以兼容既有调用方与测试。

// `mod.rs` 的同步 re-export 由并行任务补齐前，此 fn 在 crate 内暂无使用方。
#[allow(unused_imports)]
pub use visp_core::compaction::{FoldView, fold_history, fold_history_with_turn};
