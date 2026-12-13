use super::*;
use visp_core::message::ToolCallRequest;

/// 测试辅助：按旧的四参数形态构造 `TrimContext` 调用 trimmer。
fn trim(
    trimmer: &DefaultContextTrimmer,
    history: &[Message],
    max_context_tokens: u32,
    system_tokens: u32,
    output_reserve: u32,
) -> Vec<Message> {
    trimmer.trim(visp_core::context::TrimContext {
        history,
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        system_tokens,
        max_context_tokens,
        output_reserve,
    })
}

// ---- 1: DefaultContextTrimmer ----

#[test]
fn test_default_trimmer_default_values() {
    let trimmer = DefaultContextTrimmer::default();
    assert_eq!(trimmer.head_turns, 5);
    assert_eq!(trimmer.tail_turns, 10);
    assert_eq!(trimmer.tool_output_max_chars, 8000);
}

#[test]
fn test_default_context_trimmer_implements_trait() {
    // 验证实现了 ContextTrimmer trait
    fn assert_trimmer<T: ContextTrimmer>() {}
    assert_trimmer::<DefaultContextTrimmer>();

    // 验证可以通过 trait object 使用
    let trimmer: Box<dyn ContextTrimmer> = Box::new(DefaultContextTrimmer::default());
    let result = trimmer.trim(visp_core::context::TrimContext {
        history: &[],
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        system_tokens: 0,
        max_context_tokens: 1000,
        output_reserve: 100,
    });
    assert!(result.is_empty());
}

#[test]
fn test_default_context_trimmer_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DefaultContextTrimmer>();

    let trimmer: Box<dyn ContextTrimmer + Send + Sync> = Box::new(DefaultContextTrimmer::default());
    let _arc = std::sync::Arc::new(trimmer);
}

// ---- 2: Token 估算 + 预算 + 截断 ----

#[test]
fn test_estimate_msg_tokens_for_prompt_user() {
    let msg = Message::user("hello world");
    assert_eq!(
        estimate_message_tokens_for_prompt(&msg, 8000),
        msg.estimated_tokens
    );
}

#[test]
fn test_estimate_msg_tokens_for_prompt_short_tool() {
    let msg = Message::tool("short output", "call_1");
    assert_eq!(
        estimate_message_tokens_for_prompt(&msg, 8000),
        msg.estimated_tokens
    );
}

#[test]
fn test_estimate_msg_tokens_for_prompt_long_tool() {
    let long = "a".repeat(9000);
    let msg = Message::tool(&long, "id");
    // 与截断后实际消息的 estimate_message_tokens 同口径（含 tool_call_id 开销）。
    let mut truncated = msg.clone();
    truncated.content = truncate_tool_output(&long, 8000);
    assert_eq!(
        estimate_message_tokens_for_prompt(&msg, 8000),
        estimate_message_tokens(&truncated)
    );
}

#[test]
fn test_estimate_messages_tokens_for_prompt_empty() {
    assert_eq!(estimate_messages_tokens_for_prompt(&[], 8000), 0);
}

#[test]
fn test_calculate_available_standard() {
    assert_eq!(calculate_available(128_000, 4_000), 124_000);
}

#[test]
fn test_calculate_available_high_output() {
    assert_eq!(calculate_available(128_000, 8_000), 120_000);
}

#[test]
fn test_calculate_available_output_exceeds_context() {
    // Bug: max_output_tokens >= max_context_tokens caused available=0,
    // trimmer stripped all history → LLM infinite loop
    let available = calculate_available(128_000, 128_000);
    assert!(available > 0, "available must be > 0 when context > 0");
    assert_eq!(available, 32_000); // 25% reserved for input
}

#[test]
fn test_truncate_tool_output_short() {
    assert_eq!(truncate_tool_output("short", 8000), "short");
}

#[test]
fn test_truncate_tool_output_long() {
    let long = "x".repeat(9000);
    let result = truncate_tool_output(&long, 8000);
    let expected_prefix: String = "x".repeat(8000);
    assert!(result.starts_with(&expected_prefix));
    assert!(result.len() > 8000);
    assert!(result.contains("truncated"));
}

#[test]
fn test_truncate_tool_output_unicode() {
    let chinese = "你好".repeat(4500); // 9000 chars
    let result = truncate_tool_output(&chinese, 8000);
    let expected_prefix: String = "你好".repeat(4000); // 8000 chars
    assert!(result.starts_with(&expected_prefix));
    assert!(result.contains("truncated"));
}

// ---- 3: 边界函数 ----

#[test]
fn test_find_head_end_two_turns_n1() {
    let history = vec![
        Message::user("q1"),
        Message::assistant("a1"),
        Message::user("q2"),
        Message::assistant("a2"),
    ];
    assert_eq!(find_head_end(&history, 1), 2);
}

#[test]
fn test_find_head_end_not_enough_turns() {
    let history = vec![Message::user("q1"), Message::assistant("a1")];
    assert_eq!(find_head_end(&history, 5), 2);
}

#[test]
fn test_find_head_end_empty() {
    let history: Vec<Message> = vec![];
    assert_eq!(find_head_end(&history, 2), 0);
}

#[test]
fn test_find_tail_start_two_turns_n2() {
    let history = vec![
        Message::user("q1"),
        Message::assistant("a1"),
        Message::user("q2"),
        Message::assistant("a2"),
    ];
    // 总共 2 轮，倒数第 2 轮即第 1 轮起点
    assert_eq!(find_tail_start(&history, 2), 0);
}

#[test]
fn test_find_tail_start_empty() {
    let history: Vec<Message> = vec![];
    assert_eq!(find_tail_start(&history, 2), 0);
}

// ---- 4: keep_head_and_tail ----

#[test]
fn test_keep_head_and_tail_all_fit() {
    let history = vec![
        Message::user("u1"),
        Message::assistant("a1"),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    let result = keep_head_and_tail(&history, 1000, 8000);
    assert_eq!(result.len(), 4);
    assert_eq!(result[0], Message::user("u1"));
}

#[test]
fn test_keep_head_and_tail_filter_orphan_tool() {
    let a1 = Message::assistant("a1");
    // A1 has no tool_calls, so TR1 with call_a is orphaned
    let tr1 = Message::tool("tr1", "call_a");
    let history = vec![
        Message::user("u1"),
        a1,
        tr1.clone(),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    // Budget=12: fits all but TR1 is orphan (no corresponding Assistant tool_calls)
    let result = keep_head_and_tail(&history, 12, 8000);
    assert_eq!(result.len(), 4, "TR1 should be filtered as orphan");
    assert_eq!(result[0], Message::user("u1"));
    assert_eq!(result[1], Message::assistant("a1"));
    // TR1 should NOT be in result
    assert_eq!(result[2], Message::user("u2"));
    assert_eq!(result[3], Message::assistant("a2"));
}

#[test]
fn test_keep_head_and_tail_confirmed_tool_kept() {
    let mut a1 = Message::assistant("a1");
    a1.tool_calls = Some(vec![ToolCallRequest {
        id: "call_a".to_string(),
        name: "tool".to_string(),
        arguments: "{}".to_string(),
    }]);
    a1.estimated_tokens = estimate_message_tokens(&a1);
    let tr1 = Message::tool("tr1", "call_a");
    let history = vec![
        Message::user("u1"),
        a1,
        tr1.clone(),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    // Budget=16: all fit, TR1 call_id matches A1's tool_calls → kept
    let result = keep_head_and_tail(&history, 16, 8000);
    assert_eq!(result.len(), 5, "TR1 should be kept (confirmed by A1)");
    assert_eq!(result[0], Message::user("u1"));
    assert_eq!(result[1].role, Role::Assistant);
    assert_eq!(result[2], tr1);
}

#[test]
fn test_keep_head_and_tail_empty() {
    let result = keep_head_and_tail(&[], 1000, 8000);
    assert!(result.is_empty());
}

#[test]
fn test_keep_head_and_tail_no_user() {
    let history = vec![Message::assistant("a1")];
    let result = keep_head_and_tail(&history, 1000, 8000);
    assert!(result.is_empty());
}

// ---- 6: keep_head_and_tail orphan tool_call filter ----

#[test]
fn test_keep_head_and_tail_filter_orphan_toolcall() {
    // Assistant 的 tool_call 在结果中，但 tool_result 不在 → tool_call 应被过滤
    let mut a1 = Message::assistant("a1");
    a1.tool_calls = Some(vec![ToolCallRequest {
        id: "call_a".to_string(),
        name: "tool".to_string(),
        arguments: "{}".to_string(),
    }]);
    a1.estimated_tokens = estimate_message_tokens(&a1);
    let history = vec![
        Message::user("u1"),
        a1.clone(),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    // budget=12: 从后往前，u2(2)+a2(2)+a1(2) fits, u1(2) fits
    // 但 a1 有 tool_calls("call_a")，没有对应的 tool_result → 应被过滤
    let result = keep_head_and_tail(&history, 12, 8000);
    // a1 应该被过滤掉（orphan tool_call）
    assert!(
        !result
            .iter()
            .any(|m| m.role == Role::Assistant && m.tool_calls.is_some()),
        "orphan tool_call should be filtered"
    );
    assert_eq!(result[0], Message::user("u1"));
}

#[test]
fn test_keep_head_and_tail_orphan_toolcall_but_keep_result() {
    // 正常情况：assistant tool_call 和 tool_result 都在结果中 → 都保留
    let mut a1 = Message::assistant("a1");
    a1.tool_calls = Some(vec![ToolCallRequest {
        id: "call_a".to_string(),
        name: "tool".to_string(),
        arguments: "{}".to_string(),
    }]);
    a1.estimated_tokens = estimate_message_tokens(&a1);
    let tr1 = Message::tool("tr1", "call_a");
    let history = vec![
        Message::user("u1"),
        a1.clone(),
        tr1.clone(),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    // budget=20: u1(2)+a1(6)+tr1(4)+u2(2)+a2(2) = 16, all fit
    let result = keep_head_and_tail(&history, 20, 8000);
    // a1 和 tr1 应该都被保留
    let has_call = result
        .iter()
        .any(|m| m.role == Role::Assistant && m.tool_calls.is_some());
    assert!(has_call, "confirmed tool_call should be kept");
    let has_result = result.iter().any(|m| m.role == Role::Tool);
    assert!(has_result, "confirmed tool_result should be kept");
}

// ---- 7: trim (via DefaultContextTrimmer) ----

#[test]
fn test_trim_context_all_fit() {
    let trimmer = DefaultContextTrimmer::default();
    let history = vec![
        Message::user("u1"),
        Message::assistant("a1"),
        Message::user("u2"),
        Message::assistant("a2"),
    ];
    let result = trim(&trimmer, &history, 128_000, 20, 4096);
    assert_eq!(result.len(), 4);
}

/// 20 轮、每轮 user/assistant 各 ~27 token（总 ~1080）的历史。
fn twenty_turns() -> Vec<Message> {
    let mut history: Vec<Message> = Vec::new();
    for i in 1..=20 {
        history.push(Message::user(format!("u{i:0>100}")));
        history.push(Message::assistant(format!("a{i:0>100}")));
    }
    history
}

#[test]
fn test_trim_degraded_drops_middle_turns() {
    let trimmer = DefaultContextTrimmer::default();
    let history = twenty_turns();

    // available = 5000 - 4000 = 1000；budget = 900。
    // 总量 ~1080 超预算，HEAD(5 轮)+TAIL(10 轮) ~810 可容纳 → 中间 5 轮全部丢弃。
    let result = trim(&trimmer, &history, 5_000, 100, 0);

    assert_eq!(result.len(), 30, "只保留 5 轮 HEAD + 10 轮 TAIL");
    assert_eq!(&result[..10], &history[..10], "HEAD 保持原样");
    assert_eq!(&result[10..], &history[20..], "TAIL 保持原样");
    assert_eq!(result[9], history[9]);
    assert_eq!(result[10], history[20]);
}

#[test]
fn test_trim_degraded_extreme_falls_back_to_keep_head_and_tail() {
    let trimmer = DefaultContextTrimmer::default();
    let history = twenty_turns();

    // budget = 500：HEAD+TAIL 自身 (~810) 也超预算 → keep_head_and_tail。
    let result = trim(&trimmer, &history, 5_000, 500, 0);

    assert!(result.len() < 30, "保护轮次超预算时继续退化");
    assert_eq!(result[0], history[0], "保留首条 User");
    assert_eq!(result[0].role, Role::User);
}

#[test]
fn test_trim_context_empty() {
    let trimmer = DefaultContextTrimmer::default();
    let result = trim(&trimmer, &[], 1000, 20, 100);
    assert!(result.is_empty());
}

#[test]
fn test_trim_context_zero_budget() {
    let trimmer = DefaultContextTrimmer::default();
    let history = vec![Message::user("u1"), Message::assistant("a1")];
    let result = trim(&trimmer, &history, 0, 0, 0);
    // budget=0 → falls back to keep_head_and_tail
    assert!(!result.is_empty());
    assert_eq!(result[0].role, Role::User);
}

#[test]
fn test_trim_truncates_tool_output() {
    let trimmer = DefaultContextTrimmer::default();
    let long_output = "x".repeat(9000);
    let tool_msg = Message::tool(&long_output, "call_1");
    let history = vec![Message::user("u1"), tool_msg];
    let result = trim(&trimmer, &history, 128_000, 20, 4096);
    // Tool message should be truncated
    let tool_result = &result[1]; // user + tool
    assert_eq!(tool_result.role, Role::Tool);
    assert!(tool_result.content.len() < 9000);
    assert!(tool_result.content.contains("truncated"));
}

#[test]
fn test_trim_truncates_tool_output_custom_max_chars() {
    // 自定义参数：tool_output_max_chars=100 时，Tool 消息按 100 字符截断
    let trimmer = DefaultContextTrimmer {
        head_turns: 5,
        tail_turns: 10,
        tool_output_max_chars: 100,
    };
    let long_output = "x".repeat(500);
    let tool_msg = Message::tool(&long_output, "call_1");
    let history = vec![Message::user("u1"), tool_msg];
    let result = trim(&trimmer, &history, 128_000, 20, 4096);
    let tool_result = &result[1];
    assert_eq!(tool_result.role, Role::Tool);
    assert!(tool_result.content.starts_with(&"x".repeat(100)));
    assert!(!tool_result.content.contains(&"x".repeat(101)));
    assert!(tool_result.content.contains("truncated"));
}

/// A1/P0-4 回归：慢路径（超预算丢中间轮次）的截断行为保持不变。
#[test]
fn slow_path_behavior_unchanged() {
    let trimmer = DefaultContextTrimmer::default();

    // 60 轮、每轮 ~52 token：HEAD(5 轮)+TAIL(10 轮) 可容纳，中间 45 轮在慢路径被丢弃。
    let mut history: Vec<Message> = Vec::new();
    for i in 1..=60 {
        history.push(Message::user(format!("u{i:0>100}")));
        history.push(Message::assistant(format!("a{i:0>100}")));
    }
    // 尾部挂一条超长工具输出：慢路径仍须截断到 8000 字符。
    history.push(Message::tool("y".repeat(20_000), "call_big"));

    // available = 10_000 - 4_000 = 6_000；budget = 6_000 - 1_000 = 5_000。
    let result = trim(&trimmer, &history, 10_000, 1_000, 0);

    assert!(result.len() < history.len(), "慢路径应丢弃中间轮次");
    let tool = result
        .iter()
        .find(|message| message.role == Role::Tool)
        .expect("尾部工具结果应被保留");
    assert!(tool.content.contains("truncated"));
    assert_eq!(
        tool.content.chars().count(),
        8_000 + "... (truncated)".chars().count()
    );
    assert_eq!(tool.estimated_tokens, estimate_message_tokens(tool));
}
