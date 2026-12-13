//! 剪裁引擎测试。

use super::*;
use crate::index::{ContextEvent, ContextIndex};

const MAX: u32 = 10_000;
const OUTPUT: u32 = 1_000;
const SYSTEM: u32 = 1_000;
const SAFETY: u32 = 500;

fn engine(min_reclaim: u32) -> PruningEngine {
    PruningEngine {
        safety_margin_tokens: SAFETY,
        min_reclaim_tokens: min_reclaim,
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

fn tool_msg(id: u64, name: &str, chars: usize) -> Message {
    let mut msg = Message::tool("x".repeat(chars), format!("call-{id}"));
    msg.message_id = id;
    msg.tool_name = Some(name.to_string());
    msg
}

/// 某条消息被替换为占位符后的净回收量（for_prompt 口径 − 占位符自身占用）。
fn net_reclaim(message: &Message, placeholder: &str) -> u32 {
    estimate_message_tokens_for_prompt(message, TOOL_OUTPUT_MAX_CHARS).saturating_sub(
        visp_core::message::estimate_tokens(placeholder)
            + 1
            + message
                .tool_call_id
                .as_deref()
                .map(visp_core::message::estimate_tokens)
                .unwrap_or(0),
    )
}

fn completed(message_id: u64, tool: &str, args: &str, output: &str) -> ContextEvent {
    ContextEvent::ToolCompleted {
        message_id,
        tool_name: tool.to_string(),
        arguments_json: args.to_string(),
        output: output.to_string(),
    }
}

/// 两个文件读取条目（msg 1/2），均被后续写入标为 Stale。
fn stale_file_index() -> ContextIndex {
    let index = ContextIndex::new();
    index.handle(completed(
        1,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "a-content",
    ));
    index.handle(completed(
        2,
        "read_file",
        r#"{"path":"src/b.rs"}"#,
        "b-content",
    ));
    index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });
    index.handle(ContextEvent::FileWritten {
        path: "src/b.rs".to_string(),
    });
    index
}

#[test]
fn under_budget_returns_empty_plan() {
    let index = stale_file_index();
    let history = vec![
        tool_msg(1, "read_file", 4_000),
        tool_msg(2, "read_file", 4_000),
    ];
    let plan = engine(0).prune(&input(&history, Some(8_000), 0), &index, &history);

    assert!(plan.replacements.is_empty());
    assert_eq!(plan.reclaimed_tokens, 0);
}

#[test]
fn over_budget_prunes_until_deficit_covered() {
    let index = stale_file_index();
    let history = vec![
        tool_msg(1, "read_file", 4_000),
        tool_msg(2, "read_file", 4_000),
    ];
    // projected 9100，预算线 7500 → deficit 1600，单条净回收约 985，需两条。
    let plan = engine(0).prune(&input(&history, Some(9_100), 0), &index, &history);

    assert_eq!(plan.replacements.len(), 2);
    let ph = placeholder("read_file", PruneReason::StaleFile);
    let expected = net_reclaim(&history[0], &ph) + net_reclaim(&history[1], &ph);
    assert_eq!(plan.reclaimed_tokens, expected);
    assert!(plan.reclaimed_tokens >= 1_600);
}

#[test]
fn min_reclaim_filters_small_candidates() {
    let index = stale_file_index();
    let history = vec![
        tool_msg(1, "read_file", 4_000),
        tool_msg(2, "read_file", 4_000),
    ];
    // 单条约 1003 token < min_reclaim 1500 → 全部跳过。
    let plan = engine(1_500).prune(&input(&history, Some(9_100), 0), &index, &history);

    assert!(plan.replacements.is_empty());
    assert_eq!(plan.reclaimed_tokens, 0);
}

#[test]
fn anchor_none_degrades_to_history_sum() {
    let index = ContextIndex::new();
    let history: Vec<Message> = (1..=9)
        .map(|id| {
            index.handle(completed(
                id,
                "read_file",
                &format!(r#"{{"path":"src/f{id}.rs"}}"#),
                "content",
            ));
            index.handle(ContextEvent::FileWritten {
                path: format!("src/f{id}.rs"),
            });
            tool_msg(id, "read_file", 4_000)
        })
        .collect();

    // 9 × ~1003 = ~9027 > 预算线 7500 → deficit ~1527，需两条。
    let plan = engine(0).prune(&input(&history, None, 0), &index, &history);

    assert_eq!(plan.replacements.len(), 2);
    assert!(plan.reclaimed_tokens >= 1_527);
}

#[test]
fn placeholders_include_tool_name_and_reason() {
    // StaleFile
    let file_index = ContextIndex::new();
    file_index.handle(completed(
        1,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "content",
    ));
    file_index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });
    let history = vec![tool_msg(1, "read_file", 4_000)];
    let plan = engine(0).prune(&input(&history, Some(8_600), 0), &file_index, &history);
    assert_eq!(plan.replacements.len(), 1);
    assert_eq!(
        plan.replacements[0].placeholder,
        "[Tool output pruned: read_file — file content has changed]"
    );

    // Superseded
    let dup_index = ContextIndex::new();
    let args = r#"{"pattern":"foo","path":"src"}"#;
    dup_index.handle(completed(1, "grep", args, "hit"));
    dup_index.handle(completed(2, "grep", args, "hit"));
    let history = vec![tool_msg(1, "grep", 4_000), tool_msg(2, "grep", 4_000)];
    let plan = engine(0).prune(&input(&history, Some(8_600), 0), &dup_index, &history);
    assert_eq!(plan.replacements.len(), 1);
    assert_eq!(
        plan.replacements[0].placeholder,
        "[Tool output pruned: grep — superseded by a newer identical result]"
    );

    // QueryStale
    let query_index = ContextIndex::new();
    query_index.handle(completed(1, "grep", r#"{"pattern":"foo"}"#, "hit"));
    query_index.handle(ContextEvent::WorkspaceChanged);
    let history = vec![tool_msg(1, "grep", 4_000)];
    let plan = engine(0).prune(&input(&history, Some(8_600), 0), &query_index, &history);
    assert_eq!(plan.replacements.len(), 1);
    assert_eq!(
        plan.replacements[0].placeholder,
        "[Tool output pruned: grep — query results may be outdated]"
    );
}

#[test]
fn multiple_entries_for_same_message_replace_once() {
    let index = ContextIndex::new();
    // 同一消息关联两个文件读取条目。
    index.handle(completed(5, "read_file", r#"{"path":"src/a.rs"}"#, "a"));
    index.handle(completed(5, "read_file", r#"{"path":"src/b.rs"}"#, "b"));
    index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });
    index.handle(ContextEvent::FileWritten {
        path: "src/b.rs".to_string(),
    });

    let history = vec![tool_msg(5, "read_file", 8_000)];
    // deficit 1700 ≤ 单条净回收约 1985 → 只剪一次。
    let plan = engine(0).prune(&input(&history, Some(9_200), 0), &index, &history);

    assert_eq!(plan.replacements.len(), 1);
    assert_eq!(plan.replacements[0].message_id, 5);
    assert_eq!(
        plan.reclaimed_tokens,
        net_reclaim(
            &history[0],
            &placeholder("read_file", PruneReason::StaleFile)
        )
    );
}

#[test]
fn candidate_without_matching_message_is_skipped() {
    let index = ContextIndex::new();
    index.handle(completed(
        99,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "content",
    ));
    index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });

    // history 中只有 msg 1，与索引条目 msg 99 不匹配。
    let history = vec![tool_msg(1, "read_file", 4_000)];
    let plan = engine(0).prune(&input(&history, Some(9_100), 0), &index, &history);

    assert!(plan.replacements.is_empty());
    assert_eq!(plan.reclaimed_tokens, 0);
}

#[test]
fn reclaimed_tokens_sums_selected_messages() {
    let index = stale_file_index();
    let history = vec![
        tool_msg(1, "read_file", 4_000),
        tool_msg(2, "read_file", 6_000),
    ];
    let plan = engine(0).prune(&input(&history, Some(9_100), 0), &index, &history);

    let selected: u32 = plan
        .replacements
        .iter()
        .map(|replacement| {
            let message = history
                .iter()
                .find(|message| message.message_id == replacement.message_id)
                .expect("替换消息应存在于 history");
            net_reclaim(message, &replacement.placeholder)
        })
        .sum();
    assert_eq!(plan.reclaimed_tokens, selected);
    assert!(!plan.replacements.is_empty());
}

#[test]
fn higher_priority_candidates_selected_first() {
    let index = ContextIndex::new();
    index.handle(completed(
        1,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "content",
    ));
    index.handle(completed(2, "grep", r#"{"pattern":"foo"}"#, "hit"));
    index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });
    // grep 条目因工作区变化标 Stale（priority 3），文件条目 priority 1。
    index.handle(ContextEvent::WorkspaceChanged);

    let history = vec![tool_msg(1, "read_file", 5_000), tool_msg(2, "grep", 5_000)];
    // 触发线 8500，deficit 1001 ≤ 单条净回收约 1234 → 只选最高优先级。
    let plan = engine(0).prune(&input(&history, Some(8_501), 0), &index, &history);

    assert_eq!(plan.replacements.len(), 1);
    assert_eq!(plan.replacements[0].message_id, 1);
}

// ── A2/P1-5：回收量使用 for_prompt 口径 ────────────────────────────────

use crate::{TOOL_OUTPUT_MAX_CHARS, estimate_message_tokens_for_prompt};

/// 20k 字符的工具输出：for_prompt 口径 ≈ 2003 token，整条口径 ≈ 5004 token。
fn oversized_history() -> Vec<Message> {
    vec![
        tool_msg(1, "read_file", 20_000),
        tool_msg(2, "read_file", 20_000),
    ]
}

#[test]
fn reclaimed_tokens_use_for_prompt_estimate() {
    let index = stale_file_index();
    let history = oversized_history();

    // deficit = 11_500 - 7_500 = 4_000；整条口径单条 ~5004 就够，
    // for_prompt 口径单条仅 ~2003，需要两条。
    let plan = engine(0).prune(&input(&history, Some(11_500), 0), &index, &history);

    assert_eq!(
        plan.replacements.len(),
        2,
        "for_prompt 口径下单条不足以覆盖缺口"
    );
    let ph = placeholder("read_file", PruneReason::StaleFile);
    let expected: u32 = history
        .iter()
        .map(|message| net_reclaim(message, &ph))
        .sum();
    assert_eq!(plan.reclaimed_tokens, expected);
}

#[test]
fn trim_budget_converges() {
    let index = stale_file_index();
    let history = oversized_history();
    let context = input(&history, Some(11_000), 0);
    let deficit = compute_deficit(&context, SAFETY).expect("应超过触发线");
    let plan = engine(0).prune(&context, &index, &history);

    let mut trimmed = history.clone();
    for replacement in &plan.replacements {
        let message = trimmed
            .iter_mut()
            .find(|message| message.message_id == replacement.message_id)
            .expect("替换目标应存在");
        message.content = replacement.placeholder.clone();
        message.estimated_tokens = estimate_message_tokens(message);
    }

    let before: u32 = history
        .iter()
        .map(|message| estimate_message_tokens_for_prompt(message, TOOL_OUTPUT_MAX_CHARS))
        .sum();
    let after: u32 = trimmed
        .iter()
        .map(|message| estimate_message_tokens_for_prompt(message, TOOL_OUTPUT_MAX_CHARS))
        .sum();
    assert_eq!(
        plan.reclaimed_tokens,
        before - after,
        "回收量必须等于 prompt 实际缩减量（账实一致）"
    );
    assert!(
        plan.reclaimed_tokens >= deficit,
        "回收量应覆盖缺口，避免反复触发: {} < {}",
        plan.reclaimed_tokens,
        deficit
    );
}
