//! checkpoint 感知的历史折叠视图。
//!
//! 折叠只影响「发送给 LLM 的视图」，DB / 内存中的原始 history 不变。
//!
//! 该逻辑放在 `visp-core`（而非 `visp-context`）是因为装配点在 core 的
//! agent loop 内，而 `visp-context` 依赖 `visp-core`，反向依赖不被允许；
//! `visp-context::compaction::fold` 保留同名 re-export 以维持既有路径。
//!
//! 两段折叠可串联：checkpoint 折叠历史前缀，回合内折叠本回合较早的
//! iteration。视图公式（三段式）：
//!
//! ```text
//! [checkpoint 伪消息] + history[cp_idx..turn_start]
//!   + [turn 伪消息] + history[turn_start..turn_start + 1]
//!   + history[turn_up_to..]
//! ```

use crate::compaction::{
    CompactionCheckpoint, TurnFold, summary_pseudo_message, turn_summary_pseudo_message,
};
use crate::message::Message;

/// 折叠后的历史视图。
#[derive(Debug, Clone, PartialEq)]
pub struct FoldView {
    /// 实际发送给 LLM 的消息序列。
    pub messages: Vec<Message>,
    /// 被 checkpoint 摘要覆盖到的 `up_to_index`；未应用 checkpoint 折叠时为 `None`。
    pub folded_from: Option<usize>,
    /// 折叠伪消息（存在 checkpoint 折叠时取 checkpoint 伪消息，否则取 turn 伪消息）；
    /// 未折叠时为 `None`。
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
    fold_checkpoint_only(history, checkpoint)
}

/// 串联 checkpoint 折叠与回合内折叠。
///
/// 视图严格按三段式组装：
/// `[checkpoint 伪消息] + history[cp_idx..turn_start] + [turn 伪消息]
///   + history[turn_start..turn_start + 1) + history[turn_fold.up_to_index..]`，
/// 各历史切片均过滤 `skip_context` 消息。
///
/// `[turn_start + 1, up_to_index)` 已被回合摘要覆盖，不再进入视图。
///
/// - `turn_start` 是本回合 user 消息（子 agent 为初始 prompt）在 history 中的下标，
///   该消息永不被折叠（turn 折叠区间从 `turn_start + 1` 开始）。
/// - 无 checkpoint（或 checkpoint 边界非法，如指纹校验失败后调用方传 `None`）时
///   `cp_idx = 0`，即保留 `history[0..turn_start]`，仅 turn 折叠生效。
/// - `turn_fold` 为 `None` 时行为与 [`fold_history`] 逐字节一致。
/// - `turn_fold` 边界非法（`up_to_index <= turn_start` 或越界）时忽略 turn 折叠，
///   回退到仅 checkpoint 折叠。
pub fn fold_history_with_turn(
    history: &[Message],
    checkpoint: Option<&CompactionCheckpoint>,
    turn_fold: Option<&TurnFold>,
    turn_start: usize,
) -> FoldView {
    let Some(turn_fold) = turn_fold else {
        return fold_checkpoint_only(history, checkpoint);
    };
    // turn 折叠只覆盖 [turn_start + 1, up_to_index)，本回合 user 消息永不在范围内。
    if turn_start > history.len()
        || turn_fold.up_to_index <= turn_start
        || turn_fold.up_to_index > history.len()
    {
        return fold_checkpoint_only(history, checkpoint);
    }

    let checkpoint = checkpoint.filter(|cp| {
        cp.up_to_index != 0 && cp.up_to_index <= history.len() && cp.up_to_index <= turn_start
    });
    let cp_idx = checkpoint.map_or(0, |cp| cp.up_to_index);

    let mut messages = Vec::with_capacity(
        usize::from(checkpoint.is_some())
            + 1
            + (turn_start - cp_idx)
            + (turn_fold.up_to_index - turn_start)
            + (history.len() - turn_fold.up_to_index),
    );

    let checkpoint_pseudo = checkpoint.map(|cp| {
        let pseudo = summary_pseudo_message(&cp.summary);
        messages.push(pseudo.clone());
        pseudo
    });
    extend_filtered(&mut messages, &history[cp_idx..turn_start]);

    let turn_pseudo = turn_summary_pseudo_message(&turn_fold.summary);
    messages.push(turn_pseudo.clone());
    // 只保留本回合 user 消息；`history[turn_start + 1..up_to_index)` 已被摘要
    // 覆盖，不得再进入发送视图（与 checkpoint 折叠的「摘要替代原文」一致）。
    let turn_user_end = (turn_start + 1).min(turn_fold.up_to_index);
    extend_filtered(&mut messages, &history[turn_start..turn_user_end]);
    extend_filtered(&mut messages, &history[turn_fold.up_to_index..]);

    FoldView {
        messages,
        folded_from: checkpoint.map(|cp| cp.up_to_index),
        pseudo: checkpoint_pseudo.or(Some(turn_pseudo)),
    }
}

fn fold_checkpoint_only(
    history: &[Message],
    checkpoint: Option<&CompactionCheckpoint>,
) -> FoldView {
    let Some(checkpoint) = checkpoint else {
        return passthrough(history);
    };
    if checkpoint.up_to_index == 0 || checkpoint.up_to_index > history.len() {
        return passthrough(history);
    }

    let pseudo = summary_pseudo_message(&checkpoint.summary);
    let mut messages = Vec::with_capacity(1 + history.len() - checkpoint.up_to_index);
    messages.push(pseudo.clone());
    extend_filtered(&mut messages, &history[checkpoint.up_to_index..]);

    FoldView {
        messages,
        folded_from: Some(checkpoint.up_to_index),
        pseudo: Some(pseudo),
    }
}

fn extend_filtered(target: &mut Vec<Message>, source: &[Message]) {
    target.extend(source.iter().filter(|msg| !msg.skip_context).cloned());
}

fn passthrough(history: &[Message]) -> FoldView {
    FoldView {
        messages: history.to_vec(),
        folded_from: None,
        pseudo: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compaction::TURN_SUMMARY_PREFIX;

    fn user(id: u64, content: &str) -> Message {
        let mut msg = Message::user(content);
        msg.message_id = id;
        msg
    }

    fn skip_user(id: u64, content: &str) -> Message {
        let mut msg = user(id, content);
        msg.skip_context = true;
        msg
    }

    fn assistant(id: u64, content: &str) -> Message {
        let mut msg = Message::assistant(content);
        msg.message_id = id;
        msg
    }

    fn checkpoint(up_to_index: usize, summary: &str) -> CompactionCheckpoint {
        CompactionCheckpoint {
            session_id: "session-1".to_string(),
            up_to_index,
            summary: summary.to_string(),
            prev_checkpoint_id: None,
            boundary_fingerprint: "fingerprint".to_string(),
            input_tokens: 0,
            output_tokens: 0,
            provider: "provider".to_string(),
            model: "model".to_string(),
            template_version: "v1".to_string(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn turn_fold(up_to_index: usize, summary: &str) -> TurnFold {
        TurnFold {
            up_to_index,
            summary: summary.to_string(),
            summary_tokens: 10,
            reclaimed_tokens: 20,
        }
    }

    #[test]
    fn chained_view_assembly() {
        let history = vec![
            user(1, "OLD-Q"),
            assistant(2, "OLD-A"),
            user(3, "TURN-Q"),
            assistant(4, "TURN-A"),
            user(5, "TURN-Q2"),
            assistant(6, "TAIL-A"),
        ];
        let cp = checkpoint(2, "CP-SUMMARY");
        let turn = turn_fold(5, "TURN-SUMMARY");

        let view = fold_history_with_turn(&history, Some(&cp), Some(&turn), 2);

        // [checkpoint 伪消息] + [turn 伪消息] + history[2..3] + history[5..]
        assert_eq!(view.messages.len(), 2 + 1 + 1);
        assert_eq!(view.messages[0].role, crate::message::Role::User);
        assert!(
            view.messages[0]
                .content
                .starts_with(crate::compaction::SUMMARY_PREFIX)
        );
        assert!(view.messages[0].content.contains("CP-SUMMARY"));

        assert_eq!(view.messages[1].role, crate::message::Role::User);
        assert!(view.messages[1].content.starts_with(TURN_SUMMARY_PREFIX));
        assert!(view.messages[1].content.contains("TURN-SUMMARY"));

        // 本回合 user 消息保留；已被摘要覆盖的 TURN-A / TURN-Q2 不再发送。
        assert_eq!(view.messages[2], history[2]);
        // history[5..] = assistant TAIL-A
        assert_eq!(view.messages[3], history[5]);

        assert_eq!(view.folded_from, Some(2));
        assert_eq!(view.pseudo.as_ref(), Some(&view.messages[0]));
    }

    #[test]
    fn turn_fold_without_checkpoint() {
        let history = vec![
            user(1, "PREV-Q"),
            assistant(2, "PREV-A"),
            user(3, "TURN-Q"),
            assistant(4, "TURN-A"),
            assistant(5, "TAIL-A"),
        ];
        let turn = turn_fold(4, "TURN-SUMMARY");

        let view = fold_history_with_turn(&history, None, Some(&turn), 2);

        // history[0..turn_start] + [turn 伪消息] + history[2..3] + history[4..]
        assert_eq!(view.messages.len(), 2 + 1 + 1 + 1);
        assert_eq!(view.messages[0], history[0]);
        assert_eq!(view.messages[1], history[1]);
        assert_eq!(view.messages[2].role, crate::message::Role::User);
        assert!(view.messages[2].content.starts_with(TURN_SUMMARY_PREFIX));
        // 本回合 user 消息保留，已被摘要覆盖的 TURN-A 不再发送。
        assert_eq!(view.messages[3], history[2]);
        assert_eq!(view.messages[4], history[4]);
        assert_eq!(view.folded_from, None);
        assert_eq!(view.pseudo.as_ref(), Some(&view.messages[2]));
    }

    #[test]
    fn checkpoint_only_unchanged() {
        let history = vec![
            user(1, "q1"),
            assistant(2, "a1"),
            skip_user(3, "SKIP-ME"),
            user(4, "q2"),
            assistant(5, "a2"),
        ];
        let cp = checkpoint(2, "SUMMARY-BODY");

        let old = fold_history(&history, Some(&cp));
        let new = fold_history_with_turn(&history, Some(&cp), None, history.len());

        assert_eq!(new, old);
    }

    #[test]
    fn checkpoint_invalid_fallback_keeps_turn_fold() {
        let history = vec![
            user(1, "PREV-Q"),
            assistant(2, "PREV-A"),
            user(3, "TURN-Q"),
            assistant(4, "TURN-A"),
            assistant(5, "TAIL-A"),
        ];
        // 越界 checkpoint 等价于指纹校验失败后回退全量。
        let bad_cp = checkpoint(99, "STALE-SUMMARY");
        let turn = turn_fold(4, "TURN-SUMMARY");

        let view = fold_history_with_turn(&history, Some(&bad_cp), Some(&turn), 2);

        // 全量前缀 + turn 伪消息 + 本回合 user 消息 + 切割点之后的尾部，
        // 不含 checkpoint 伪消息。
        assert_eq!(view.messages.len(), 2 + 1 + 1 + 1);
        assert_eq!(view.messages[0], history[0]);
        assert_eq!(view.messages[1], history[1]);
        assert_eq!(view.messages[2].role, crate::message::Role::User);
        assert!(view.messages[2].content.starts_with(TURN_SUMMARY_PREFIX));
        assert_eq!(view.messages[3], history[2]);
        assert_eq!(view.messages[4], history[4]);
        assert!(
            view.messages
                .iter()
                .all(|msg| !msg.content.contains("STALE-SUMMARY"))
        );
        assert_eq!(view.folded_from, None);
    }

    #[test]
    fn skip_context_not_in_view() {
        let history = vec![
            user(1, "OLD-Q"),
            assistant(2, "OLD-A"),
            user(3, "TURN-Q"),
            skip_user(4, "SKIP-TURN"),
            assistant(5, "TURN-A"),
            user(6, "TAIL-Q"),
            skip_user(7, "SKIP-TAIL"),
        ];
        let cp = checkpoint(2, "CP-SUMMARY");
        let turn = turn_fold(5, "TURN-SUMMARY");

        let view = fold_history_with_turn(&history, Some(&cp), Some(&turn), 2);

        assert!(
            view.messages
                .iter()
                .all(|msg| !msg.content.contains("SKIP-TURN") && !msg.content.contains("SKIP-TAIL"))
        );
        // checkpoint 伪消息 + turn 伪消息 + history[2]（本回合 user）+
        // history[5..] 的 1 条非 skip 消息；折叠区间内的 TURN-A 不再发送。
        assert_eq!(view.messages.len(), 2 + 1 + 1);
        assert_eq!(view.messages[2], history[2], "本回合 user 消息必须保留");
        assert_eq!(view.messages[3], history[5]);
    }

    #[test]
    fn no_fold_full_history() {
        let history = vec![
            user(1, "q1"),
            assistant(2, "a1"),
            skip_user(3, "SKIP-ME"),
            user(4, "q2"),
        ];

        let view = fold_history_with_turn(&history, None, None, 2);

        assert_eq!(view.messages, history);
        assert_eq!(view.folded_from, None);
        assert_eq!(view.pseudo, None);
    }
}
