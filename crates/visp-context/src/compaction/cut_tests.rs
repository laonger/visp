//! `select_cut_point` 测试。

use super::*;
use crate::compaction::test_support::*;
use visp_core::message::{Message, Role};

fn turn(id: u64, tokens: u32) -> Vec<Message> {
    vec![
        with_tokens(user(id, &format!("user {id}")), tokens),
        with_tokens(assistant(id + 1_000, &format!("assistant {id}")), tokens),
    ]
}

fn history(turn_count: usize, tokens_per_message: u32) -> Vec<Message> {
    (0..turn_count)
        .flat_map(|i| turn((i as u64 + 1) * 10, tokens_per_message))
        .collect()
}

fn policy(keep_recent_turns: usize, target_tokens: u64, current_tokens: u64) -> CutPolicy {
    CutPolicy {
        keep_recent_turns,
        target_tokens,
        current_tokens,
        force: false,
    }
}

#[test]
fn empty_history_none() {
    let policy = policy(2, 100, 400);
    assert_eq!(select_cut_point(&[], 0, &policy), None);
}

#[test]
fn short_history_none() {
    let history = history(2, 50);
    let policy = policy(3, 50, 200);
    assert_eq!(select_cut_point(&history, 0, &policy), None);
}

#[test]
fn cut_on_turn_boundary() {
    let history = history(4, 50);
    let policy = policy(2, 250, 400);
    let cut = select_cut_point(&history, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 4, "应切在第三个回合起点");
    assert_eq!(history[cut].role, Role::User);
    assert_eq!(history[cut - 1].role, Role::Assistant);
}

#[test]
fn never_splits_tool_pair() {
    for seed in 0..500u64 {
        let mut rng = Lcg::new(seed);
        let turn_count = 1 + rng.range(8) as usize;
        let mut builder = HistoryBuilder::default();

        for turn_idx in 0..turn_count {
            let mut question = user(builder.next_id(), &format!("q{turn_idx}"));
            if rng.range(10) == 0 {
                question.skip_context = true;
            }
            builder.push(with_tokens(question, 10 + rng.range(90) as u32));

            let call_count = rng.range(3);
            if call_count > 0 {
                let mut calls = Vec::new();
                for _ in 0..call_count {
                    calls.push(format!("call-{}", builder.next_id()));
                }
                let request_refs: Vec<(&str, &str)> =
                    calls.iter().map(|id| (id.as_str(), "read_file")).collect();
                let assistant_id = builder.next_id();
                builder.push(with_tokens(
                    assistant_with_calls(assistant_id, "working", &request_refs),
                    10 + rng.range(90) as u32,
                ));
                for call_id in &calls {
                    let tool_id = builder.next_id();
                    builder.push(with_tokens(
                        tool(tool_id, call_id, "tool output"),
                        10 + rng.range(90) as u32,
                    ));
                }
            }

            let done_id = builder.next_id();
            builder.push(with_tokens(
                assistant(done_id, "done"),
                10 + rng.range(90) as u32,
            ));
        }

        let history = builder.into_messages();
        let prev_up_to = rng.range(history.len() as u64 + 2) as usize;
        let current_tokens = 1_000 + rng.range(5_000);
        let target_tokens = rng.range(current_tokens + 1);
        let keep_recent_turns = rng.range(4) as usize;
        let policy = policy(keep_recent_turns, target_tokens, current_tokens);

        let Some(cut) = select_cut_point(&history, prev_up_to, &policy) else {
            continue;
        };
        assert!(cut > prev_up_to, "cut 必须大于 prev_up_to");
        assert!(cut < history.len(), "cut 必须留下至少一条消息");
        assert_eq!(history[cut].role, Role::User, "cut 必须落在回合边界");
        assert!(
            !splits_pair(&history, cut),
            "cut 不得拆开 tool_call / tool 配对（seed={seed}）"
        );
    }
}

#[test]
fn respects_prev_up_to() {
    let history = history(5, 50);
    let prev_up_to = 3;
    let policy = policy(2, 200, 500);
    let cut = select_cut_point(&history, prev_up_to, &policy).expect("应能选出切割点");

    assert!(cut > prev_up_to);
    assert_eq!(history[cut].role, Role::User);
    assert_eq!(cut, 6);
}

#[test]
fn expands_when_insufficient() {
    // 3 个回合：最近两个回合体量很大，保留它们无法满足 target。
    let history = vec![
        with_tokens(user(1, "u1"), 10),
        with_tokens(assistant(2, "a1"), 10),
        with_tokens(user(3, "u2"), 100),
        with_tokens(assistant(4, "a2"), 100),
        with_tokens(user(5, "u3"), 20),
        with_tokens(assistant(6, "a3"), 20),
    ];
    let policy = policy(2, 100, 260);
    let floor_cut = 2; // 保留 u2/u3 两个回合的边界
    let cut = select_cut_point(&history, 0, &policy).expect("应能选出切割点");

    assert!(
        cut > floor_cut,
        "保留 keep_recent_turns 仍超目标时应继续扩大压缩范围（cut 后移）"
    );
    assert_eq!(cut, 4);
    assert_eq!(history[cut].role, Role::User);
}

#[test]
fn no_progress_when_all_folded() {
    let history = history(4, 50);
    let prev_up_to = history.len() - 2; // 最后一条回合起点
    let policy = policy(1, 100, 400);
    assert_eq!(select_cut_point(&history, prev_up_to, &policy), None);
}

#[test]
fn skips_skip_context_in_turn_count() {
    let mut history = history(3, 50);
    // 尾部追加一条 skip_context 的 user 消息：它不是一个真实回合。
    history.push(with_tokens(skip_user(999, "skip-command"), 50));

    let policy = policy(2, 200, 350);
    let cut = select_cut_point(&history, 0, &policy).expect("应能选出切割点");

    assert_eq!(cut, 2, "skip_context 不计入保留回合，cut 应停在 u2 起点");
    assert_eq!(history[cut].role, Role::User);
    assert!(!history[cut].skip_context);
}

#[test]
fn preserves_first_user_anchor() {
    let history = history(4, 50);
    let policy = policy(2, 390, 400);
    let cut = select_cut_point(&history, 0, &policy).expect("应能选出切割点");

    assert!(cut > 0, "首条 user 不应被单独留在一个残缺回合里");
    assert_eq!(cut, 2);
    assert_eq!(history[cut].role, Role::User);
    // 首条 user 会进入摘要输入，由 `build_summary_input` 固定保留。
    assert_eq!(history[0].role, Role::User);
}

// ========== 属性测试辅助 ==========

#[derive(Default)]
struct HistoryBuilder {
    next_id: u64,
    messages: Vec<Message>,
}

impl HistoryBuilder {
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn push(&mut self, msg: Message) {
        self.messages.push(msg);
    }

    fn into_messages(self) -> Vec<Message> {
        self.messages
    }
}

/// 直接检查 `cut` 是否拆开配对，独立于实现里的私有函数。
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
