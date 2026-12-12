//! 回合内压缩的 iteration 块切割点选择（实现已上移至 `visp_core`）。
//!
//! 装配点在 core 的 agent loop 内，且 `visp-context` 依赖 `visp-core`（反向
//! 依赖不被允许），因此实现落在 `visp_core::compaction::turn_cut`；此处保留
//! 同名 re-export 以维持既有路径与测试导入。

pub use visp_core::compaction::turn_cut::{TurnCutPolicy, select_turn_cut_point};
