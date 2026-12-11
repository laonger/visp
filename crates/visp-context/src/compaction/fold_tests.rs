//! `fold_history` 测试。

use super::*;
use crate::compaction::test_support::*;
use visp_core::compaction::{CompactionCheckpoint, SUMMARY_PREFIX};
use visp_core::message::Message;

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

fn sum_tokens(messages: &[Message]) -> u64 {
    messages
        .iter()
        .map(|msg| u64::from(msg.estimated_tokens))
        .sum()
}

#[test]
fn no_checkpoint_passthrough() {
    let history = vec![
        user(1, "q1"),
        assistant(2, "a1"),
        skip_user(3, "skip"),
        assistant(4, "a2"),
    ];
    let view = fold_history(&history, None);

    assert_eq!(view.messages.len(), history.len());
    assert_eq!(view.messages, history);
    assert_eq!(view.folded_from, None);
    assert_eq!(view.pseudo, None);
}

#[test]
fn checkpoint_prefixes_pseudo() {
    let history = vec![
        user(1, "q1"),
        assistant(2, "a1"),
        user(3, "q2"),
        assistant(4, "a2"),
        user(5, "q3"),
    ];
    let checkpoint = checkpoint(2, "SUMMARY-BODY");
    let view = fold_history(&history, Some(&checkpoint));

    assert_eq!(view.folded_from, Some(2));
    assert_eq!(view.messages.len(), 1 + 3);
    assert!(view.messages[0].content.starts_with(SUMMARY_PREFIX));
    assert!(view.messages[0].content.contains("SUMMARY-BODY"));
    assert_eq!(view.messages[1..], history[2..]);
    assert!(view.pseudo.is_some());
}

#[test]
fn up_to_index_out_of_range_falls_back() {
    let history = vec![user(1, "q1"), assistant(2, "a1")];
    let checkpoint = checkpoint(99, "SUMMARY");
    let view = fold_history(&history, Some(&checkpoint));

    assert_eq!(view.messages, history);
    assert_eq!(view.folded_from, None);
    assert_eq!(view.pseudo, None);
}

#[test]
fn skip_context_filtered_after_fold() {
    let history = vec![
        user(1, "q1"),
        assistant(2, "a1"),
        skip_user(3, "SKIP-ME"),
        user(4, "q2"),
        assistant(5, "a2"),
    ];
    let checkpoint = checkpoint(1, "SUMMARY");
    let view = fold_history(&history, Some(&checkpoint));

    assert_eq!(view.folded_from, Some(1));
    assert!(
        view.messages
            .iter()
            .all(|msg| !msg.content.contains("SKIP-ME"))
    );
    assert_eq!(view.messages.len(), 1 + 3);
    assert!(view.messages[0].content.starts_with(SUMMARY_PREFIX));
}

#[test]
fn fold_reduces_tokens() {
    let mut history = Vec::new();
    for i in 0..10u64 {
        history.push(with_tokens(user(i * 2 + 1, "question"), 100));
        history.push(with_tokens(assistant(i * 2 + 2, "answer"), 100));
    }
    let before = sum_tokens(&history);
    let checkpoint = checkpoint(18, "short summary");
    let view = fold_history(&history, Some(&checkpoint));

    assert!(sum_tokens(&view.messages) < before);
    assert_eq!(view.messages.len(), 3);
}

#[test]
fn pseudo_not_persisted_marker() {
    let history = vec![user(1, "q1"), assistant(2, "a1"), user(3, "q2")];
    let checkpoint = checkpoint(2, "SUMMARY");
    let view = fold_history(&history, Some(&checkpoint));

    let pseudo = view.pseudo.expect("应生成伪消息");
    assert_eq!(pseudo.message_id, 0, "伪消息不参与 message_id 序列");
    assert_eq!(view.messages[0].message_id, 0);
    assert!(view.messages[1..].iter().all(|msg| msg.message_id != 0));
}
