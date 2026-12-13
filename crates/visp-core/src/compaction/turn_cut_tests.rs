//! `select_turn_cut_point` 测试。

use super::*;
use crate::compaction::test_support::*;
use crate::message::{Message, Role};

fn tool_block(base_id: u64, tokens: u32) -> Vec<Message> {
    let call_id = format!("call-{base_id}");
    vec![
        with_tokens(
            assistant_with_calls(base_id, "working", &[(call_id.as_str(), "read_file")]),
            tokens,
        ),
        with_tokens(tool(base_id + 1, &call_id, "output"), tokens),
    ]
}

fn policy(keep_recent_iterations: usize, current_tokens: u64) -> TurnCutPolicy {
    TurnCutPolicy {
        keep_recent_iterations,
        current_tokens,
        available_tokens: 1_000,
        trigger_ratio: 0.50,
    }
}

fn history_of(blocks: Vec<Vec<Message>>) -> Vec<Message> {
    let mut history = vec![with_tokens(user(1, "turn request"), 10)];
    for block in blocks {
        history.extend(block);
    }
    history
}

#[test]
fn never_splits_tool_pair() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
    ]);
    // idx: 0 user, 1 assistant(call), 2 tool, 3 assistant(call), 4 tool, 5 assistant(call), 6 tool
    let policy = policy(1, 610);
    let cut = select_turn_cut_point(&history, 0, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 3);
    assert_eq!(history[cut].role, Role::Assistant);
    assert!(!splits_pair(&history, cut), "cut 不得拆开 tool 配对");
    assert_eq!(
        history[cut - 1].role,
        Role::Tool,
        "tool 结果应与调用同被折叠"
    );
}

#[test]
fn never_folds_turn_user_message() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
    ]);
    let policy = policy(1, 610);
    let cut = select_turn_cut_point(&history, 0, 0, &policy).expect("应能选出切割点");

    assert!(cut > 0, "切割点必须在 turn_start 之后");
    assert_eq!(history[0].role, Role::User);
    // 折叠范围是 [turn_start + 1, cut)，不含 history[turn_start]。
    assert_eq!(history[0].content, "turn request");
}

#[test]
fn respects_keep_recent_iterations() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
        tool_block(40, 100),
    ]);
    // idx: 0 user, 1..=8 四组 assistant+tool
    let policy = TurnCutPolicy {
        keep_recent_iterations: 2,
        current_tokens: 810,
        available_tokens: 1_000,
        trigger_ratio: 0.45,
    };
    let cut = select_turn_cut_point(&history, 0, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 5);
    let complete_blocks = history[cut..]
        .iter()
        .filter(|msg| msg.role == Role::Assistant)
        .count();
    assert!(
        complete_blocks >= 2,
        "切割点之后至少保留 2 个完整块，实际 {complete_blocks}"
    );
}

#[test]
fn oldest_first_minimal_fold() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
        tool_block(40, 100),
    ]);
    let policy = TurnCutPolicy {
        keep_recent_iterations: 1,
        current_tokens: 810,
        available_tokens: 1_000,
        trigger_ratio: 0.65,
    };
    let cut = select_turn_cut_point(&history, 0, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 3, "应选择最旧且已达标（折叠量最小）的候选点");
    assert_eq!(history[cut].role, Role::Assistant);
}

#[test]
fn no_cut_when_target_unreachable() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
        tool_block(40, 100),
    ]);
    let policy = TurnCutPolicy {
        keep_recent_iterations: 2,
        current_tokens: 810,
        available_tokens: 1_000,
        trigger_ratio: 0.40,
    };
    assert_eq!(select_turn_cut_point(&history, 0, 0, &policy), None);
}

#[test]
fn no_cut_without_complete_block() {
    // 回合内只有一条尚未拿到工具结果的 assistant：没有完整块。
    let history = vec![
        with_tokens(user(1, "turn request"), 10),
        with_tokens(
            assistant_with_calls(2, "working", &[("call-a", "read_file")]),
            100,
        ),
    ];
    let policy = policy(1, 110);
    assert_eq!(select_turn_cut_point(&history, 0, 0, &policy), None);
}

#[test]
fn ephemeral_never_on_cut_point() {
    let history = vec![
        with_tokens(user(1, "turn request"), 10),
        with_tokens(
            assistant_with_calls(2, "working", &[("call-a", "read_file")]),
            50,
        ),
        with_tokens(tool(3, "call-a", "output"), 50),
        with_tokens(system(4, "doom loop warning"), 50),
        with_tokens(assistant(5, "next"), 50),
        with_tokens(
            assistant_with_calls(6, "working", &[("call-b", "read_file")]),
            50,
        ),
        with_tokens(tool(7, "call-b", "output"), 50),
    ];
    let policy = TurnCutPolicy {
        keep_recent_iterations: 1,
        current_tokens: 310,
        available_tokens: 1_000,
        trigger_ratio: 0.30,
    };
    let cut = select_turn_cut_point(&history, 0, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 4);
    assert_eq!(history[cut].role, Role::Assistant);
    assert_ne!(history[cut].role, Role::System, "ephemeral 不得成为切割点");
    assert_eq!(
        history[3].role,
        Role::System,
        "ephemeral 位于块内部、被折叠"
    );
}

#[test]
fn respects_prev_up_to_index() {
    let history = history_of(vec![
        tool_block(10, 100),
        tool_block(20, 100),
        tool_block(30, 100),
        tool_block(40, 100),
    ]);
    // 首次折叠已覆盖到 idx 4（第二组的 tool 结果）。
    let prev_up_to = 4;
    let policy = TurnCutPolicy {
        keep_recent_iterations: 1,
        current_tokens: 810,
        available_tokens: 1_000,
        trigger_ratio: 0.65,
    };
    let cut = select_turn_cut_point(&history, 0, prev_up_to, &policy).expect("应能选出切割点");

    assert!(
        cut > prev_up_to,
        "二次折叠候选必须从已有 up_to_index 之后开始"
    );
    assert_eq!(cut, 5);
}

// ── 摘要目标预算（P1-6）：`min(max_summary_tokens, segment − deficit)` ────────

#[test]
fn target_tokens_capped_by_max_summary_tokens() {
    // available 1000 × 0.5 = 500，current 1000 → deficit 500；
    // segment 远大于预算时由配置上界收紧。
    let policy = policy(1, 1_000);
    assert_eq!(policy.summary_target_tokens(10_000, 1_500), 1_500);
    assert_eq!(
        policy.summary_target_tokens(10_000, 0),
        0,
        "配置上界为 0 时尊重配置，不凭空放大"
    );
}

#[test]
fn target_tokens_minus_deficit() {
    // segment 800 − deficit 500 = 300，小于配置上界 1500。
    let policy = policy(1, 1_000);
    assert_eq!(policy.summary_target_tokens(800, 1_500), 300);
}

#[test]
fn target_tokens_floor_at_minimum() {
    // deficit 超过段长：不放大、不产生 0 目标，夹到最小 1。
    let policy = policy(1, 1_000);
    assert_eq!(policy.summary_target_tokens(200, 1_500), 1);
    assert_eq!(policy.summary_target_tokens(0, 1_500), 1);
}

/// 独立于实现检查 `cut` 是否拆开配对。
fn splits_pair(history: &[Message], cut: usize) -> bool {
    for msg in &history[..cut] {
        if msg.role != Role::Assistant {
            continue;
        }
        let Some(calls) = &msg.tool_calls else {
            continue;
        };
        for call in calls {
            let result_after_cut = history[cut..].iter().any(|later| {
                later.role == Role::Tool && later.tool_call_id.as_deref() == Some(call.id.as_str())
            });
            if result_after_cut {
                return true;
            }
        }
    }
    false
}
