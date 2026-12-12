//! `build_turn_summary_input` 测试。

use super::*;
use crate::compaction::test_support::*;

#[test]
fn turn_user_request_first_and_truncated() {
    let history = vec![
        user(1, "THE ORIGINAL REQUEST"),
        assistant(2, "step-one"),
        assistant(3, "step-two"),
    ];
    let input = build_turn_summary_input(&history, 0, 3, None, 0, 10_000);

    assert!(
        input
            .messages_text
            .starts_with("[turn] user: THE ORIGINAL REQUEST"),
        "本回合 user 请求必须置于最前"
    );

    // 预算极小时，可裁剪消息被丢弃，请求本身受保护不被截断。
    let tight = build_turn_summary_input(&history, 0, 3, None, 0, 1);
    assert!(tight.messages_text.contains("THE ORIGINAL REQUEST"));
    assert!(tight.dropped_count > 0, "其余消息应被最旧优先丢弃");
}

#[test]
fn assistant_and_tool_char_limits() {
    let history = vec![
        user(1, "q"),
        assistant(2, &"y".repeat(6_000)),
        tool(3, "call-1", &"x".repeat(3_000)),
    ];
    let input = build_turn_summary_input(&history, 0, 3, None, 0, 100_000);

    assert!(input.messages_text.contains("[truncated]"));
    assert_eq!(
        input.messages_text.matches('y').count(),
        4_000,
        "助手文本应截断到 4000 字符"
    );
    assert_eq!(
        input.messages_text.matches('x').count(),
        2_000,
        "工具输出应截断到 2000 字符"
    );
}

#[test]
fn total_budget_oldest_first_drop() {
    let mut history = vec![user(1, "FIRST-REQUEST")];
    for i in 0..20u64 {
        history.push(assistant(10 + i, &"z".repeat(400)));
    }
    history.push(assistant(100, "LATEST"));

    // 摘要窗口 1000 → 预算 600 token，远小于序列化总量。
    let input = build_turn_summary_input(&history, 0, history.len(), None, 0, 1_000);

    assert!(input.messages_text.contains("FIRST-REQUEST"), "请求受保护");
    assert!(input.messages_text.contains("LATEST"), "最新消息应保留");
    assert!(
        !input.messages_text.contains("[1] assistant"),
        "最旧消息应先被丢弃"
    );
    assert!(input.messages_text.contains("条消息因体量省略"));
    assert!(input.dropped_count > 0);
    assert!(input.estimated_tokens <= 600, "总量应回落到预算内");
}

#[test]
fn prev_turn_summary_prepended() {
    let history = vec![user(1, "REQUEST"), assistant(2, "step")];
    let input = build_turn_summary_input(&history, 0, 2, Some("OLD TURN SUMMARY"), 0, 10_000);

    assert_eq!(input.prev_summary.as_deref(), Some("OLD TURN SUMMARY"));
    assert!(input.messages_text.contains("增量更新"));
    let summary_pos = input.messages_text.find("OLD TURN SUMMARY").unwrap();
    let request_pos = input.messages_text.find("[turn] user: REQUEST").unwrap();
    assert!(summary_pos < request_pos, "上一份回合摘要必须置首");
}

#[test]
fn skip_context_excluded() {
    let history = vec![
        user(1, "REQUEST"),
        skip_user(2, "SKIP-ME"),
        assistant(3, "visible-step"),
    ];
    let input = build_turn_summary_input(&history, 0, 3, None, 0, 10_000);

    assert!(!input.messages_text.contains("SKIP-ME"));
    assert!(input.messages_text.contains("visible-step"));
}

#[test]
fn window_zero_follows_session() {
    let mut history = vec![user(1, "REQUEST")];
    for i in 0..10u64 {
        history.push(assistant(10 + i, &"z".repeat(400)));
    }

    // 摘要窗口为 0 → 跟随会话窗口：小窗口触发丢弃，大窗口不丢弃。
    let small = build_turn_summary_input(&history, 0, history.len(), None, 0, 50);
    let large = build_turn_summary_input(&history, 0, history.len(), None, 0, 10_000);
    assert!(small.dropped_count > 0, "小会话窗口应触发丢弃");
    assert_eq!(large.dropped_count, 0, "大会话窗口不应丢弃");

    // 显式摘要窗口优先于会话窗口。
    let explicit = build_turn_summary_input(&history, 0, history.len(), None, 10_000, 50);
    assert_eq!(explicit.dropped_count, 0);
}
