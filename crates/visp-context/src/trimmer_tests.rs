//! `PruningTrimmer` 调度与替换测试。

use super::*;
use crate::engine::PruneReplacement;
use crate::index::{ContextEvent, EntryState};

const MAX: u32 = 10_000;
const OUTPUT: u32 = 1_000;
const SYSTEM: u32 = 1_000;
const SAFETY: u32 = 500;
/// available = MAX - OUTPUT - SYSTEM；deficit = projected - (available - SAFETY)
const BUDGET_LINE: u32 = MAX - OUTPUT - SYSTEM - SAFETY;

fn engine() -> PruningEngine {
    PruningEngine {
        safety_margin_tokens: SAFETY,
        min_reclaim_tokens: 1,
    }
}

fn input<'a>(history: &'a [Message], anchor: Option<u32>, pending: i64) -> TrimContext<'a> {
    TrimContext {
        history,
        anchor_prompt_tokens: anchor,
        pending_append_tokens: pending,
        system_tokens: SYSTEM,
        max_context_tokens: MAX,
        output_reserve: OUTPUT,
    }
}

fn tool_msg(id: u64, chars: usize) -> Message {
    let mut msg = Message::tool("x".repeat(chars), format!("call-{id}"));
    msg.message_id = id;
    msg.tool_name = Some("read_file".to_string());
    msg
}

fn completed(message_id: u64, path: &str) -> ContextEvent {
    ContextEvent::ToolCompleted {
        message_id,
        tool_name: "read_file".to_string(),
        arguments_json: format!(r#"{{"path":"{path}"}}"#),
        output: "content".to_string(),
    }
}

/// 两条 `read_file` 条目，随后写入同路径使其全部变为 Stale。
fn two_stale_files() -> ContextIndex {
    let index = ContextIndex::new();
    index.handle(completed(1, "a.rs"));
    index.handle(completed(2, "b.rs"));
    index.handle(ContextEvent::FileWritten {
        path: "a.rs".to_string(),
    });
    index.handle(ContextEvent::FileWritten {
        path: "b.rs".to_string(),
    });
    index
}

/// 两条过期工具结果的基础历史（各约 1000 token）。
fn two_tool_history() -> Vec<Message> {
    vec![
        Message::user("q"),
        Message::assistant("a"),
        tool_msg(1, 4_000),
        tool_msg(2, 4_000),
    ]
}

#[test]
fn over_budget_replaces_placeholders_without_changing_shape() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let history = two_tool_history();

    // projected=9500 > available+safety=8500 → deficit=2000；两条候选各 ~1003 token。
    let result = trimmer.trim(input(&history, Some(9_500), 0));

    assert_eq!(result.len(), history.len(), "消息条数不变");
    for (i, original) in history.iter().enumerate() {
        assert_eq!(result[i].role, original.role, "role 不变");
        assert_eq!(result[i].message_id, original.message_id);
        assert_eq!(result[i].tool_call_id, original.tool_call_id);
        assert_eq!(result[i].tool_calls, original.tool_calls);
    }

    let placeholder = &result[2].content;
    assert!(placeholder.contains("pruned"), "应为占位符: {placeholder}");
    assert!(placeholder.contains("read_file"));
    assert_eq!(result[3].content, result[2].content);

    // 传入原件绝不被修改。
    assert_eq!(history[2].content, "x".repeat(4_000));
    assert_eq!(history[3].content, "x".repeat(4_000));
    assert_eq!(history[2].estimated_tokens, 1_003);
}

#[test]
fn under_budget_returns_unchanged_copy() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let history = two_tool_history();

    let result = trimmer.trim(input(&history, Some(8_000), 0));
    assert_eq!(result, history);
    // 未触发剪裁，条目状态保持 Stale。
    assert!(
        trimmer
            .index()
            .entries()
            .iter()
            .all(|entry| entry.state == EntryState::Stale)
    );
}

#[test]
fn no_anchor_estimation_under_budget_returns_unchanged_copy() {
    let index = two_stale_files();
    let trimmer = PruningTrimmer::new(index, engine());
    let history = two_tool_history();

    let result = trimmer.trim(input(&history, None, 0));
    assert_eq!(result, history);
}

#[test]
fn pruned_entries_not_selected_again_on_second_trim() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let history = two_tool_history();

    let first = trimmer.trim(input(&history, Some(9_500), 0));
    assert!(
        trimmer
            .index()
            .entries()
            .iter()
            .all(|entry| entry.state == EntryState::Pruned),
        "剪裁后条目应为 Pruned"
    );

    // 第二轮：引擎不再产出候选（不会重复替换同一消息）。
    let second = trimmer.trim(input(&first, Some(9_500), 0));
    assert_eq!(second, first);
    assert_eq!(
        second
            .iter()
            .filter(|m| m.content.contains("pruned"))
            .count(),
        2
    );
}

#[test]
fn insufficient_reclaim_falls_back_to_base_trimmer() {
    let index = ContextIndex::new();
    index.handle(completed(1, "a.rs"));
    index.handle(ContextEvent::FileWritten {
        path: "a.rs".to_string(),
    });

    // 一个候选仅回收 ~1000 token，缺口 22_500 → 必须兜底删轮。
    let mut history = vec![
        Message::user("q0"),
        tool_msg(1, 4_000),
        Message::assistant("a0"),
    ];
    for _ in 0..30 {
        history.push(Message::user("u".repeat(400)));
        history.push(Message::assistant("a".repeat(400)));
    }

    let trimmer = PruningTrimmer::new(index, engine());
    let result = trimmer.trim(input(&history, Some(30_000), 0));

    assert!(
        result.len() < history.len(),
        "兜底应物理丢弃部分轮次: {} vs {}",
        result.len(),
        history.len()
    );
}

#[test]
fn non_tool_message_id_is_skipped_safely() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());

    let mut user = Message::user("original user");
    user.message_id = 1;
    let mut history = vec![user, tool_msg(2, 100)];

    let plan = vec![
        PruneReplacement {
            message_id: 1, // 指向非 tool 消息 → 跳过
            placeholder: "SHOULD-NOT-APPLY".to_string(),
        },
        PruneReplacement {
            message_id: 999, // 不存在 → 跳过
            placeholder: "MISSING".to_string(),
        },
        PruneReplacement {
            message_id: 2, // 正常替换
            placeholder: "[Tool output pruned: read_file — test]".to_string(),
        },
    ];

    let pruned = trimmer.apply_replacements(&mut history, &plan);

    assert_eq!(history[0].content, "original user");
    assert_eq!(history[1].content, "[Tool output pruned: read_file — test]");
    assert_eq!(pruned, trimmer.index().entries_for_message(2));
    assert!(!pruned.is_empty());
}

#[test]
fn compute_deficit_with_anchor_and_pending() {
    let history = two_tool_history();

    // 9000 - (8000 - 500)
    assert_eq!(
        compute_deficit(&input(&history, Some(9_000), 0), SAFETY),
        Some(1_500)
    );
    // 追加量为负按 0 处理：7600 未触发。
    assert_eq!(
        compute_deficit(&input(&history, Some(7_600), -1_000), SAFETY),
        None
    );
    // anchor + pending 参与估算：8500 + 500 = 9000。
    assert_eq!(
        compute_deficit(&input(&history, Some(8_500), 500), SAFETY),
        Some(1_500)
    );
    // 触发线上沿：8500 不剪；8501 超出 1 → 缺口 = 1001。
    assert_eq!(
        compute_deficit(&input(&history, Some(8_500), 0), SAFETY),
        None
    );
    assert_eq!(
        compute_deficit(&input(&history, Some(8_501), 0), SAFETY),
        Some(1_001)
    );
}

#[test]
fn compute_deficit_without_anchor_estimates_history() {
    let history = two_tool_history();
    assert_eq!(
        compute_deficit(&input(&history, None, 0), SAFETY),
        None,
        "按条估算总量不足预算线"
    );

    let big = vec![tool_msg(1, 40_000)];
    let projected: u32 = big.iter().map(estimate_message_tokens).sum();
    assert!(projected > BUDGET_LINE);
    assert_eq!(
        compute_deficit(&input(&big, None, 0), SAFETY),
        Some(projected - BUDGET_LINE)
    );

    // 与引擎判定一致：同一入参下引擎要么返回空计划，要么口径相同。
    let index = ContextIndex::new();
    let plan = engine().prune(&input(&history, None, 0), &index, &history);
    assert_eq!(plan.reclaimed_tokens, 0);
}

#[test]
fn pruned_message_tokens_follow_placeholder_size() {
    let index = two_stale_files();
    let trimmer = PruningTrimmer::new(index, engine());
    let history = two_tool_history();

    let result = trimmer.trim(input(&history, Some(9_500), 0));
    assert_eq!(
        result[2].estimated_tokens,
        estimate_message_tokens(&result[2])
    );
    assert!(result[2].estimated_tokens < history[2].estimated_tokens);
}

#[test]
fn pruning_trimmer_is_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<PruningTrimmer>();
}

// ── A1/P0-4：快路径也执行 8000 字符工具输出截断 ──────────────────────────

#[test]
fn fast_path_truncates_oversized_tool_output() {
    let trimmer = PruningTrimmer::new(ContextIndex::new(), engine());
    let history = vec![Message::user("q"), tool_msg(1, 20_000)];

    // 锚点 8_000 未超触发线 → 走快路径；但超长工具输出仍必须截断。
    let result = trimmer.trim(input(&history, Some(8_000), 0));

    let tool = &result[1];
    assert!(tool.content.contains("truncated"), "快路径应截断工具输出");
    assert_eq!(
        tool.content.chars().count(),
        8_000 + "... (truncated)".chars().count()
    );
    assert_eq!(tool.estimated_tokens, estimate_message_tokens(tool));
    // 输入原件不被修改。
    assert_eq!(history[1].content, "x".repeat(20_000));
}

#[test]
fn fast_path_anchors_truncated_tokens() {
    let trimmer = PruningTrimmer::new(ContextIndex::new(), engine());
    let history = vec![Message::user("q"), tool_msg(1, 40_000)];
    let raw_tokens: u32 = history.iter().map(estimate_message_tokens).sum();
    assert!(raw_tokens > BUDGET_LINE, "原文口径会触发剪裁");

    // 无锚点：预算按「截断后视图」估算 → 截断后不超线，快路径只截断、不剪裁。
    let result = trimmer.trim(input(&history, None, 0));
    assert_eq!(result.len(), history.len(), "截断后未超预算，不应删除消息");
    let truncated_tokens: u32 = result.iter().map(estimate_message_tokens).sum();
    assert!(
        truncated_tokens < BUDGET_LINE,
        "锚点口径应按截断后 token 计入: {truncated_tokens}"
    );
    assert_eq!(
        result[1].estimated_tokens,
        estimate_message_tokens(&result[1])
    );
    assert!(!result[1].content.contains("pruned"));
}

// ── A3/P0-1：剪裁结果落回 history 原件 ─────────────────────────────────

#[test]
fn pruned_content_persists_across_requests() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let mut history = two_tool_history();

    let first = trimmer.trim(input(&history, Some(9_500), 0));
    assert!(first[2].content.contains("pruned"));

    let writebacks = trimmer.take_writebacks();
    assert_eq!(writebacks.len(), 2, "每条实际替换都应产生回写");
    let delta = visp_core::context::apply_trim_writebacks(&mut history, writebacks);
    assert!(delta < 0, "回写应缩减占用: {delta}");

    // 占位符已落回 history 原件，原文保留给摘要读取。
    assert!(history[2].content.contains("pruned"));
    assert_eq!(
        history[2].pruned_original.as_deref(),
        Some("x".repeat(4_000).as_str())
    );
    assert_eq!(
        history[2].estimated_tokens,
        estimate_message_tokens(&history[2])
    );

    // 下一轮请求：发送视图直接用持久化后的占位符，原文不回归。
    let second = trimmer.trim(input(&history, Some(9_500), 0));
    assert_eq!(second[2].content, history[2].content);
    assert_eq!(second[3].content, history[3].content);
    assert!(
        trimmer.take_writebacks().is_empty(),
        "已持久化的占位符不应重复回写"
    );
}

#[test]
fn terminal_pruned_entries_not_reselected() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let mut history = two_tool_history();

    let view = trimmer.trim(input(&history, Some(9_500), 0));
    visp_core::context::apply_trim_writebacks(&mut history, trimmer.take_writebacks());
    assert!(
        trimmer
            .index()
            .entries()
            .iter()
            .all(|entry| entry.state == EntryState::Pruned),
        "剪裁后索引条目应为 Pruned 终态"
    );

    // 第二轮仍超预算，但终态条目不再被策略选中：视图与 history 均保持占位符。
    let second = trimmer.trim(input(&history, Some(9_500), 0));
    assert_eq!(second.len(), view.len());
    for (sent, persisted) in second.iter().zip(history.iter()) {
        assert_eq!(sent.content, persisted.content);
        assert_eq!(sent.estimated_tokens, persisted.estimated_tokens);
    }
    assert!(trimmer.take_writebacks().is_empty());
    assert!(
        trimmer
            .index()
            .entries()
            .iter()
            .all(|entry| entry.state == EntryState::Pruned)
    );
}

#[test]
fn usage_anchor_matches_persisted_view() {
    let trimmer = PruningTrimmer::new(two_stale_files(), engine());
    let mut history = two_tool_history();

    let sent_view = trimmer.trim(input(&history, Some(9_500), 0));
    visp_core::context::apply_trim_writebacks(&mut history, trimmer.take_writebacks());

    // 无锚点时预算按 history 逐条估算；持久化后的 history 必须与发送视图同口径，
    // 否则下一轮会按原文尺寸误判为超预算。
    let persisted_tokens: u32 = history.iter().map(estimate_message_tokens).sum();
    let sent_tokens: u32 = sent_view.iter().map(estimate_message_tokens).sum();
    assert_eq!(persisted_tokens, sent_tokens);
    assert_eq!(
        compute_deficit(&input(&history, None, 0), SAFETY),
        compute_deficit(&input(&sent_view, None, 0), SAFETY)
    );
}
