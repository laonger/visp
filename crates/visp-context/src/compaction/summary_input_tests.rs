//! `build_summary_input` 测试。

use super::*;
use crate::compaction::test_support::*;

#[test]
fn includes_prev_summary_head() {
    let history = vec![user(1, "hello"), assistant(2, "hi")];
    let input = build_summary_input(&history, Some("OLD SUMMARY"), 0, history.len(), 10_000);

    assert_eq!(input.prev_summary.as_deref(), Some("OLD SUMMARY"));
    assert!(input.messages_text.contains("OLD SUMMARY"));
    assert!(input.messages_text.contains("增量更新"));

    let summary_pos = input.messages_text.find("OLD SUMMARY").unwrap();
    let first_message_pos = input.messages_text.find("[0] user: hello").unwrap();
    assert!(summary_pos < first_message_pos, "前序摘要必须位于最前");
}

#[test]
fn truncates_tool_output() {
    let tool_output = "x".repeat(3_000);
    let history = vec![user(1, "q"), tool(2, "call-1", &tool_output)];
    let input = build_summary_input(&history, None, 0, history.len(), 100_000);

    assert!(input.messages_text.contains("[truncated]"));
    assert_eq!(
        input.messages_text.matches('x').count(),
        2_000,
        "工具输出应截断到 2000 字符"
    );
}

#[test]
fn truncates_assistant_text() {
    let assistant_text = "y".repeat(6_000);
    let history = vec![user(1, "q"), assistant(2, &assistant_text)];
    let input = build_summary_input(&history, None, 0, history.len(), 100_000);

    assert!(input.messages_text.contains("[truncated]"));
    assert_eq!(
        input.messages_text.matches('y').count(),
        4_000,
        "助手文本应截断到 4000 字符"
    );
}

#[test]
fn drops_oldest_when_over_limit() {
    let mut history = vec![user(1, "FIRST-REQUEST")];
    for i in 0..10u64 {
        history.push(assistant(10 + i, &"z".repeat(400)));
    }
    history.push(assistant(99, "LATEST"));

    let input = build_summary_input(&history, None, 0, history.len(), 100);

    assert!(
        input.messages_text.contains("FIRST-REQUEST"),
        "首条 user 固定保留"
    );
    assert!(input.messages_text.contains("LATEST"), "最新消息应保留");
    assert!(input.messages_text.contains("条消息因体量省略"));
    assert!(input.dropped_count > 0);
    assert!(input.estimated_tokens <= 100, "总量应回落到上限内");
}

#[test]
fn excludes_skip_context() {
    let history = vec![
        user(1, "visible-user"),
        skip_user(2, "SKIP-ME"),
        assistant(3, "visible-assistant"),
    ];
    let input = build_summary_input(&history, None, 0, history.len(), 10_000);

    assert!(!input.messages_text.contains("SKIP-ME"));
    assert!(input.messages_text.contains("visible-user"));
    assert!(input.messages_text.contains("visible-assistant"));
}

#[test]
fn excludes_folded_prefix() {
    let history = vec![
        user(1, "PREFIX-0"),
        assistant(2, "PREFIX-1"),
        user(3, "INSIDE-A"),
        assistant(4, "INSIDE-B"),
    ];
    let input = build_summary_input(&history, None, 2, 4, 10_000);

    assert!(!input.messages_text.contains("PREFIX"));
    assert!(input.messages_text.contains("INSIDE-A"));
    assert!(input.messages_text.contains("INSIDE-B"));
    assert!(input.messages_text.contains("[2] user: INSIDE-A"));
}

#[test]
fn empty_range_yields_empty() {
    let history = vec![user(1, "a"), assistant(2, "b"), user(3, "c")];
    let input = build_summary_input(&history, None, 3, 2, 1_000);

    assert!(input.messages_text.is_empty());
    assert_eq!(input.estimated_tokens, 0);
    assert_eq!(input.dropped_count, 0);
    assert_eq!(input.prev_summary, None);
}

#[test]
fn limit_is_respected() {
    let mut history = vec![user(1, "FIRST")];
    for i in 0..20u64 {
        history.push(assistant(10 + i, &"q".repeat(200)));
    }

    let limit = 200;
    let input = build_summary_input(&history, None, 0, history.len(), limit);

    assert!(
        input.estimated_tokens <= limit,
        "实际 {} > 上限 {limit}",
        input.estimated_tokens
    );
    assert!(input.messages_text.contains("FIRST"));
    assert!(input.dropped_count > 0);
}

/// A3/P0-1：剪裁回写后正文是占位符，摘要输入仍读原文。
#[test]
fn summary_reads_original() {
    let placeholder = "[Tool output pruned: read_file — file content has changed]";
    let mut pruned = tool(2, "call-1", placeholder);
    pruned.pruned_original = Some("ORIGINAL-TOOL-BODY".to_string());
    let history = vec![user(1, "q"), pruned];

    let input = build_summary_input(&history, None, 0, history.len(), 100_000);

    assert!(input.messages_text.contains("ORIGINAL-TOOL-BODY"));
    assert!(!input.messages_text.contains("pruned"));
}
