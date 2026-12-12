//! checkpoint 感知的历史折叠视图。
//!
//! 折叠只影响「发送给 LLM 的视图」，DB / 内存中的原始 history 不变。
//!
//! 该逻辑放在 `visp-core`（而非 `visp-context`）是因为装配点在 core 的
//! agent loop 内，而 `visp-context` 依赖 `visp-core`，反向依赖不被允许；
//! `visp-context::compaction::fold` 保留同名 re-export 以维持既有路径。

use crate::compaction::{CompactionCheckpoint, summary_pseudo_message};
use crate::message::Message;

/// 折叠后的历史视图。
#[derive(Debug, Clone, PartialEq)]
pub struct FoldView {
    /// 实际发送给 LLM 的消息序列。
    pub messages: Vec<Message>,
    /// 被摘要覆盖到的 `up_to_index`；未折叠时为 `None`。
    pub folded_from: Option<usize>,
    /// 折叠伪消息；未折叠时为 `None`。
    pub pseudo: Option<Message>,
}

/// 按 checkpoint 折叠历史。
///
/// - 无 checkpoint：原样返回全量 history；
/// - 有 checkpoint：`[摘要伪消息] + history[up_to_index..]`，并过滤
///   `skip_context` 消息；
/// - `up_to_index == 0` 或越界（`> history.len()`）：回退全量，
///   `folded_from = None`；
/// - 伪消息由 [`summary_pseudo_message`] 构造，不带 `message_id`，不落库。
pub fn fold_history(history: &[Message], checkpoint: Option<&CompactionCheckpoint>) -> FoldView {
    let Some(checkpoint) = checkpoint else {
        return passthrough(history);
    };
    if checkpoint.up_to_index == 0 || checkpoint.up_to_index > history.len() {
        return passthrough(history);
    }

    let pseudo = summary_pseudo_message(&checkpoint.summary);
    let mut messages = Vec::with_capacity(1 + history.len() - checkpoint.up_to_index);
    messages.push(pseudo.clone());
    messages.extend(
        history[checkpoint.up_to_index..]
            .iter()
            .filter(|msg| !msg.skip_context)
            .cloned(),
    );

    FoldView {
        messages,
        folded_from: Some(checkpoint.up_to_index),
        pseudo: Some(pseudo),
    }
}

fn passthrough(history: &[Message]) -> FoldView {
    FoldView {
        messages: history.to_vec(),
        folded_from: None,
        pseudo: None,
    }
}
