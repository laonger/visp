//! 回合内压缩端到端验收测试（设计 §9 验收标准 1/2/4/8/9）。
//!
//! 覆盖五个验收用例：
//! 1. `e2e_long_turn_folds`：长回合走完整 `run_agent_loop`，越线后下一请求
//!    视图含回合伪消息、被折叠内容不再发送，原始 history / 会话存储不变。
//! 2. `e2e_pair_integrity`：任意切割点无孤儿 tool 结果；ephemeral（system）
//!    不落在切割点上。
//! 3. `e2e_ledger_consistency`：有/无锚点两路径占用测量与扣减公式正确；
//!    `max_per_turn` / 冷却 / `min_iteration` 守卫各自生效。
//! 4. `e2e_checkpoint_chaining`：checkpoint + turn 两段折叠拼接；指纹失败
//!    回退全量时 turn 折叠仍生效；回合结束后无残留。
//! 5. `e2e_disabled_byte_identical`：`enabled = false` 时视图/账本/状态零变化。
//!
//! 长回合用例复用既有 `RecordingCompactor`（in_turn_compaction_tests）与
//! 标准 `run_agent_loop`；仅新增一个捕获请求消息的 provider 和输出大结果的
//! mock 工具。

use super::in_turn_compaction_tests::{
    RecordingCompactor, append_blocks, attach, block, enable_in_turn, msg, test_ctx, turn_history,
};
use super::*;
use crate::compaction::{
    CompactionCheckpoint, CompactionError, InTurnCompactor, InTurnPolicy, SUMMARY_PREFIX,
    TURN_SUMMARY_PREFIX, TurnFold, TurnFoldState, boundary_fingerprint, fold_history_with_turn,
    occupied_tokens, view_tokens,
};
use crate::context::NoopTrimmer;
use crate::session::InMemorySessionStore;
use crate::tool::Tool;
use futures::stream;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

// ── 长回合脚手架 ──────────────────────────────────────────────────────────────

/// 记录每次请求发送消息的 mock provider。
struct CapturingProvider {
    phases: Vec<Vec<ChatEvent>>,
    sends: Mutex<Vec<Vec<Message>>>,
    calls: AtomicUsize,
}

impl CapturingProvider {
    fn new(phases: Vec<Vec<ChatEvent>>) -> Self {
        Self {
            phases,
            sends: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        }
    }

    fn sends(&self) -> Vec<Vec<Message>> {
        self.sends.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl LlmProvider for CapturingProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        _tools: &[ToolDefinition],
        _config: &LlmConfig,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        self.sends.lock().unwrap().push(messages.to_vec());
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let events = self
            .phases
            .get(idx)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(Ok);
        Ok(Box::pin(stream::iter(events)))
    }
}

/// 返回大段工具输出的 mock 工具；内容带 `CHUNK-{tag}:` 标记便于断言。
struct BigOutputTool;

#[async_trait::async_trait]
impl Tool for BigOutputTool {
    fn name(&self) -> &str {
        "big_output"
    }
    fn description(&self) -> &str {
        "returns a large deterministic output"
    }
    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    async fn execute(&self, arguments: serde_json::Value, _: &ToolContext) -> ToolResult {
        let tag = arguments
            .get("tag")
            .and_then(|value| value.as_str())
            .unwrap_or("0");
        ToolResult::success(format!("CHUNK-{tag}:{}", "x".repeat(3_600)))
    }
}

/// 构造一个「工具调用 + Done」的 provider 阶段。
fn tool_phase(tag: usize) -> Vec<ChatEvent> {
    vec![
        ChatEvent::ToolCall {
            id: format!("call-{tag}"),
            name: "big_output".to_string(),
            arguments: format!("{{\"tag\":\"{tag}\"}}"),
        },
        ChatEvent::Done,
    ]
}

fn final_phase(text: &str) -> Vec<ChatEvent> {
    vec![ChatEvent::TextDelta(text.to_string()), ChatEvent::Done]
}

fn e2e_policy() -> InTurnPolicy {
    InTurnPolicy {
        enabled: true,
        apply_to_sub_agents: true,
        trigger_ratio: 0.80,
        min_iteration: 3,
        keep_recent_iterations: 1,
        max_per_turn: 1,
        max_summary_tokens: 1500,
        failure_cooldown_iterations: 5,
    }
}

struct LoopOutcome {
    sends: Vec<Vec<Message>>,
    stored: Vec<Message>,
}

/// 用真实 `run_agent_loop` 跑一个回合（小窗口、大工具输出）。
async fn run_long_turn(
    policy: InTurnPolicy,
    compactor: Option<Arc<dyn InTurnCompactor + Send + Sync>>,
    phases: Vec<Vec<ChatEvent>>,
    user_text: &str,
) -> LoopOutcome {
    let trimmer: Arc<dyn crate::context::ContextTrimmer + Send + Sync> = Arc::new(NoopTrimmer);
    let mgr = Arc::new(SessionManager::new(InMemorySessionStore::new()));
    let config = LlmConfig {
        max_context_tokens: 5_000,
        max_output_tokens: 500,
        ..Default::default()
    };
    let session = mgr.create(Path::new("/tmp"), config).unwrap();
    let sid = session.id.clone();
    let rules = Arc::new(vec![crate::agent_definition::PermissionRule {
        permission: "*".to_string(),
        pattern: "*".to_string(),
        action: crate::agent_definition::PermissionAction::Allow,
    }]);
    let mut ctx = mgr.start_loop(&sid, &trimmer, None, Some(rules)).unwrap();
    ctx.compaction.in_turn = policy;
    // 折叠目标留出较宽空间，避免一次折叠吞掉所有块。
    ctx.compaction.target_ratio = 0.60;
    ctx.in_turn_compactor = compactor;

    let provider = Arc::new(CapturingProvider::new(phases));
    let dyn_provider: Arc<dyn LlmProvider> = provider.clone();

    let registry = Arc::new(ToolRegistry::new());
    registry.register(Arc::new(BigOutputTool)).unwrap();
    let rule_engine = Arc::new(RuleEngine::new(Path::new("/tmp")).unwrap());
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(256);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });

    run_agent_loop(
        dyn_provider,
        registry,
        rule_engine,
        mgr.clone(),
        ctx,
        &AgentConfig::default(),
        Message::user(user_text),
        tx,
    )
    .await;
    drain.await.ok();

    LoopOutcome {
        sends: provider.sends(),
        stored: mgr.get_messages(&sid).unwrap(),
    }
}

fn has_turn_pseudo(messages: &[Message]) -> bool {
    messages
        .iter()
        .any(|message| message.content.starts_with(TURN_SUMMARY_PREFIX))
}

fn sent_contains(messages: &[Message], needle: &str) -> bool {
    messages
        .iter()
        .any(|message| message.content.contains(needle))
}

/// 去掉运行时计时字段，便于跨两次运行比较「请求/落库内容」。
fn normalized(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .cloned()
        .map(|mut message| {
            message.tool_result_duration_ms = None;
            message.provider_metadata = None;
            message
        })
        .collect()
}

fn normalized_sends(sends: &[Vec<Message>]) -> Vec<Vec<Message>> {
    sends.iter().map(|messages| normalized(messages)).collect()
}

// ── 验收 1：长回合折叠 ────────────────────────────────────────────────────────

#[tokio::test]
async fn e2e_long_turn_folds() {
    let compactor = RecordingCompactor::ok("E2E-TURN-SUMMARY");
    let mut phases: Vec<Vec<ChatEvent>> = (0..6).map(tool_phase).collect();
    phases.push(final_phase("done"));

    let outcome = run_long_turn(
        e2e_policy(),
        Some(compactor.clone()),
        phases,
        "LONG-TURN-REQUEST",
    )
    .await;

    assert_eq!(outcome.sends.len(), 7, "6 次工具调用 + 1 次收尾");
    assert_eq!(compactor.calls(), 1, "max_per_turn=1 只折叠一次");

    // 首个带回合伪消息的请求在下一次 iteration 出现；此后每个请求都带。
    let first_pseudo = outcome
        .sends
        .iter()
        .position(|messages| has_turn_pseudo(messages))
        .expect("越线后必须出现回合摘要伪消息");
    assert!(first_pseudo >= 3, "min_iteration 之前不得折叠");
    for (idx, messages) in outcome.sends.iter().enumerate().skip(first_pseudo) {
        let pseudo_count = messages
            .iter()
            .filter(|message| message.content.starts_with(TURN_SUMMARY_PREFIX))
            .count();
        assert_eq!(pseudo_count, 1, "第 {idx} 次请求应恰有一份回合伪消息");
        assert_eq!(
            messages
                .iter()
                .filter(|message| message.content == "LONG-TURN-REQUEST")
                .count(),
            1,
            "本回合用户请求必须保留且只出现一次"
        );
    }

    // 折叠前请求能看到早期工具输出；折叠后不再发送。
    assert!(sent_contains(&outcome.sends[1], "CHUNK-0:"), "折叠前应发送");
    let last = outcome.sends.last().unwrap();
    assert!(!sent_contains(last, "CHUNK-0:"), "被折叠内容不得再发送");
    assert!(sent_contains(last, "CHUNK-5:"), "最近 iteration 保留");
    assert!(
        last.iter()
            .any(|message| message.content.contains("E2E-TURN-SUMMARY")),
        "视图应携带摘要正文"
    );

    // 原始 history / 会话存储不变：完整保留每条消息，无伪消息落库。
    assert_eq!(
        outcome.stored.len(),
        1 + 6 * 2 + 1,
        "user + 6×(assistant+tool) + final assistant"
    );
    assert_eq!(outcome.stored[0].content, "LONG-TURN-REQUEST");
    for tag in 0..6 {
        assert!(
            outcome
                .stored
                .iter()
                .any(|message| message.content.contains(&format!("CHUNK-{tag}:"))),
            "落库历史必须保留 CHUNK-{tag}"
        );
    }
    assert!(
        !outcome
            .stored
            .iter()
            .any(|message| message.content.starts_with(TURN_SUMMARY_PREFIX)),
        "回合内伪消息不得写入持久化历史"
    );
}

// ── 验收 2：配对完整性 ────────────────────────────────────────────────────────

fn call_request(id: &str) -> ToolCallRequest {
    ToolCallRequest {
        id: id.to_string(),
        name: "read_file".to_string(),
        arguments: "{}".to_string(),
    }
}

fn tool_msg(id: u64, call_id: &str, content: &str, tokens: u32) -> Message {
    let mut message = Message::tool(content, call_id);
    message.message_id = id;
    message.tool_name = Some("read_file".to_string());
    message.estimated_tokens = tokens;
    message
}

/// 构造含多调用块、单调用块与 ephemeral system 消息的回合历史。
fn pair_fixture() -> (Vec<Message>, usize) {
    let mut history = vec![
        msg(Role::User, "OLD-TURN-REQUEST", 10, 1),
        msg(Role::Assistant, "OLD-TURN-ANSWER", 800, 2),
        msg(Role::User, "CURRENT-TURN-REQUEST", 10, 3),
    ];
    // 块 1：一个 assistant 带两个 tool 调用。
    let mut multi = Message::assistant("multi");
    multi.message_id = 4;
    multi.estimated_tokens = 100;
    multi.tool_calls = Some(vec![call_request("call-a1"), call_request("call-a2")]);
    history.push(multi);
    history.push(tool_msg(5, "call-a1", "OUT-A1", 100));
    history.push(tool_msg(6, "call-a2", "OUT-A2", 100));
    history.push(msg(Role::System, "EPHEMERAL-1", 5, 7));

    // 块 2..5：单调用块，块尾各有一条 ephemeral。
    let mut id = 8;
    for block_idx in 0..4 {
        let call_id = format!("call-b{block_idx}");
        let mut assistant = Message::assistant("step");
        assistant.message_id = id;
        assistant.estimated_tokens = 100;
        assistant.tool_calls = Some(vec![call_request(&call_id)]);
        history.push(assistant);
        id += 1;
        history.push(tool_msg(id, &call_id, "OUT", 100));
        id += 1;
        history.push(msg(Role::System, "EPHEMERAL-NEXT", 5, id));
        id += 1;
    }
    // 尾部 ephemeral（不在任何块边界上）。
    history.push(msg(Role::System, "EPHEMERAL-TAIL", 5, id));

    (history, 2)
}

/// 断言视图中 assistant(tool_calls) 与 tool 结果同侧，无孤儿。
fn assert_pair_integrity(history: &[Message], cut: usize, view: &[Message]) {
    for (msg_idx, message) in history.iter().enumerate() {
        if let Some(calls) = &message.tool_calls {
            for call in calls {
                let result_idx = history.iter().position(|candidate| {
                    candidate.role == Role::Tool
                        && candidate.tool_call_id.as_deref() == Some(call.id.as_str())
                });
                if let Some(result_idx) = result_idx {
                    let folded_together = msg_idx < cut && result_idx < cut;
                    let kept_together = msg_idx >= cut && result_idx >= cut;
                    assert!(
                        folded_together || kept_together,
                        "调用 {} 与结果必须同侧（cut={cut}）",
                        call.id
                    );
                }
            }
        }
    }

    // 视图侧独立校验：无孤儿 tool 结果、无孤立 tool_calls。
    let mut cloned = view.to_vec();
    let before = cloned.len();
    cleanup_orphan_tool_uses(&mut cloned);
    assert_eq!(before, cloned.len(), "折叠视图不应含孤儿 tool 配对");
    let call_ids: BTreeSet<&str> = view
        .iter()
        .filter_map(|message| message.tool_calls.as_ref())
        .flatten()
        .map(|call| call.id.as_str())
        .collect();
    for message in view {
        if message.role == Role::Tool
            && let Some(call_id) = message.tool_call_id.as_deref()
        {
            assert!(
                call_ids.contains(call_id),
                "tool 结果 {call_id} 在视图中没有对应 assistant 调用"
            );
        }
    }
}

#[test]
fn e2e_pair_integrity() {
    let (history, turn_start) = pair_fixture();
    let current_user = history[turn_start].content.clone();
    let total = view_tokens(&history);
    let assistant_starts: Vec<usize> = history
        .iter()
        .enumerate()
        .filter(|(idx, message)| *idx > turn_start && message.role == Role::Assistant)
        .map(|(idx, _)| idx)
        .collect();

    let mut observed_cuts = BTreeSet::new();
    for prev_up_to in std::iter::once(0).chain(assistant_starts.iter().copied()) {
        for keep_recent in 1..=3usize {
            for trigger_ratio in [0.4f32, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95] {
                let policy = crate::compaction::TurnCutPolicy {
                    keep_recent_iterations: keep_recent,
                    current_tokens: total,
                    available_tokens: total,
                    trigger_ratio,
                };
                let Some(cut) = crate::compaction::select_turn_cut_point(
                    &history, turn_start, prev_up_to, &policy,
                ) else {
                    continue;
                };
                observed_cuts.insert(cut);

                assert!(cut > turn_start, "切割点必须落在本回合 user 消息之后");
                assert!(cut > prev_up_to, "二次折叠必须从旧边界之后继续");
                assert_eq!(
                    history[cut].role,
                    Role::Assistant,
                    "切割点只能落在 iteration 边界（assistant 起点）"
                );
                assert_ne!(history[cut].role, Role::System, "ephemeral 不得成为切割点");

                let fold = TurnFold {
                    up_to_index: cut,
                    summary: "PAIR-SUMMARY".to_string(),
                    summary_tokens: 4,
                    reclaimed_tokens: 0,
                };
                let view = fold_history_with_turn(&history, None, Some(&fold), turn_start);
                assert!(
                    view.messages
                        .iter()
                        .any(|message| message.content == current_user),
                    "本回合 user 请求永不折叠"
                );
                assert!(
                    view.messages
                        .iter()
                        .any(|message| message.content == "OLD-TURN-REQUEST"),
                    "回合前缀不受 turn 折叠影响"
                );
                assert_pair_integrity(&history, cut, &view.messages);
            }
        }
    }

    assert!(
        observed_cuts.len() >= 3,
        "扫描应覆盖多个不同切割点，实际：{observed_cuts:?}"
    );
}

// ── 验收 4：账本一致性 ────────────────────────────────────────────────────────

fn set_policy(ctx: &mut AgentLoopContext, policy: InTurnPolicy) {
    ctx.compaction.in_turn = policy;
}

#[tokio::test]
async fn e2e_ledger_consistency() {
    // ── 有锚点：首次折叠 ────────────────────────────────────────────────
    let compactor = RecordingCompactor::sequence(&["S", "SUMMARY-2"]);
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);
    ctx.anchor_prompt_tokens = Some(7_500);
    ctx.pending_append_tokens = 0;

    // 8_010 > 9_000 × 0.8 = 7_200 → 触发。
    assert!(super::maybe_compact_in_turn(&mut ctx, 3, "sess-e2e").await);
    let fold = ctx.turn_fold_state.fold.clone().expect("fold 应存在");
    assert_eq!(fold.reclaimed_tokens, 6_000);

    let expected_anchor = 7_500u64 - (fold.reclaimed_tokens - fold.summary_tokens);
    assert_eq!(ctx.anchor_prompt_tokens, Some(expected_anchor));
    assert_eq!(ctx.pending_append_tokens, 0);
    assert_eq!(
        occupied_tokens(ctx.anchor_prompt_tokens, ctx.pending_append_tokens, 0),
        expected_anchor,
        "有锚点：下一 iteration 占用 = anchor + pending − 净回收"
    );

    // ── 有锚点：二次折叠（旧摘要被替换，净变化 = −新增折叠 + 新旧摘要差）──
    append_blocks(&mut ctx.history, 3, 2_000);
    // 模拟一次真实响应后的锚点自校准。
    ctx.anchor_prompt_tokens = Some(8_000);
    ctx.pending_append_tokens = 0;
    let previous = fold;
    assert!(super::maybe_compact_in_turn(&mut ctx, 4, "sess-e2e").await);
    let second = ctx.turn_fold_state.fold.clone().expect("二次 fold 应存在");
    let new_folded = second.reclaimed_tokens - previous.reclaimed_tokens;
    let summary_delta = second.summary_tokens as i64 - previous.summary_tokens as i64;
    let expected_second = 8_000u64 - (new_folded as i64 - summary_delta) as u64;
    assert_eq!(
        occupied_tokens(ctx.anchor_prompt_tokens, ctx.pending_append_tokens, 0),
        expected_second,
        "二次折叠净变化 = −新增折叠量 + (新摘要 − 旧摘要)"
    );
    // 视图整段估算反映累计折叠结果（旧摘要被替换而非叠加）。
    let second_view = fold_history_with_turn(
        &ctx.history,
        None,
        ctx.turn_fold_state.fold.as_ref(),
        ctx.turn_start_index,
    );
    assert_eq!(
        second_view
            .messages
            .iter()
            .filter(|message| message.content.starts_with(TURN_SUMMARY_PREFIX))
            .count(),
        1,
        "二次折叠后视图只有一份最新的回合伪消息"
    );

    // ── 无锚点：占用按折叠后视图整段估算，不做扣减 ──────────────────────
    let no_anchor = RecordingCompactor::ok("S");
    let mut bare = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut bare);
    attach(&mut bare, &no_anchor);
    assert!(super::maybe_compact_in_turn(&mut bare, 3, "sess-e2e").await);
    assert_eq!(
        bare.anchor_prompt_tokens, None,
        "无锚点路径不得凭空生成锚点"
    );
    assert_eq!(bare.pending_append_tokens, 0);
    let bare_view = fold_history_with_turn(
        &bare.history,
        None,
        bare.turn_fold_state.fold.as_ref(),
        bare.turn_start_index,
    );
    let bare_tokens = view_tokens(&bare_view.messages);
    assert_eq!(
        occupied_tokens(
            bare.anchor_prompt_tokens,
            bare.pending_append_tokens,
            bare_tokens
        ),
        bare_tokens,
        "无锚点：占用 = 折叠后视图整段估算"
    );

    // ── 守卫：max_per_turn ─────────────────────────────────────────────
    let capped = RecordingCompactor::ok("S");
    let mut cap_ctx = test_ctx(turn_history(4, 2_000));
    let mut cap_policy = e2e_policy();
    cap_policy.max_per_turn = 1;
    set_policy(&mut cap_ctx, cap_policy);
    attach(&mut cap_ctx, &capped);
    assert!(super::maybe_compact_in_turn(&mut cap_ctx, 3, "sess-e2e").await);
    append_blocks(&mut cap_ctx.history, 4, 2_000);
    cap_ctx.anchor_prompt_tokens = Some(9_500);
    assert!(
        !super::maybe_compact_in_turn(&mut cap_ctx, 4, "sess-e2e").await,
        "max_per_turn 用尽后不得再折叠"
    );
    assert_eq!(capped.calls(), 1);

    // ── 守卫：min_iteration ───────────────────────────────────────────
    let early = RecordingCompactor::ok("S");
    let mut early_ctx = test_ctx(turn_history(4, 2_000));
    let mut early_policy = e2e_policy();
    early_policy.min_iteration = 5;
    set_policy(&mut early_ctx, early_policy);
    attach(&mut early_ctx, &early);
    assert!(!super::maybe_compact_in_turn(&mut early_ctx, 4, "sess-e2e").await);
    assert_eq!(early.calls(), 0, "min_iteration 之前不得调用摘要");
    assert!(super::maybe_compact_in_turn(&mut early_ctx, 5, "sess-e2e").await);

    // ── 守卫：失败冷却 ────────────────────────────────────────────────
    let failing = RecordingCompactor::failing(CompactionError::Provider("boom".into()));
    let mut fail_ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut fail_ctx);
    attach(&mut fail_ctx, &failing);
    assert!(!super::maybe_compact_in_turn(&mut fail_ctx, 3, "sess-e2e").await);
    assert_eq!(fail_ctx.turn_fold_state.last_failure_iteration, Some(3));
    assert!(!super::maybe_compact_in_turn(&mut fail_ctx, 4, "sess-e2e").await);
    assert_eq!(failing.calls(), 1, "冷却期内不得重复调用摘要");
    assert!(!super::maybe_compact_in_turn(&mut fail_ctx, 8, "sess-e2e").await);
    assert_eq!(failing.calls(), 2, "3 + 5 = 8 解除冷却");
}

// ── 验收 8：checkpoint 串联 ──────────────────────────────────────────────────

fn checkpoint_fixture() -> (Vec<Message>, usize) {
    let mut history = vec![
        msg(Role::User, "OLD-Q", 10, 1),
        msg(Role::Assistant, "OLD-A", 2_000, 2),
        msg(Role::User, "TURN-Q", 10, 3),
    ];
    let mut id = 4;
    for _ in 0..4 {
        history.extend(block(id, 2_000));
        id += 2;
    }
    (history, 2)
}

fn checkpoint(history: &[Message], up_to_index: usize, summary: &str) -> CompactionCheckpoint {
    CompactionCheckpoint {
        session_id: "sess-e2e".to_string(),
        up_to_index,
        summary: summary.to_string(),
        prev_checkpoint_id: None,
        boundary_fingerprint: boundary_fingerprint(history, up_to_index).unwrap(),
        input_tokens: 0,
        output_tokens: 0,
        provider: "test".to_string(),
        model: "test".to_string(),
        template_version: "v1".to_string(),
        created_at: 0,
        updated_at: 0,
    }
}

#[tokio::test]
async fn e2e_checkpoint_chaining() {
    let (history, turn_start) = checkpoint_fixture();
    let valid_cp = checkpoint(&history, 2, "CP-SUMMARY");

    // ── 有效 checkpoint：两段折叠拼接 ─────────────────────────────────
    let compactor = RecordingCompactor::ok("TURN-SUMMARY");
    let mut ctx = test_ctx(history.clone());
    ctx.turn_start_index = turn_start;
    ctx.compaction.target_ratio = 0.60;
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);
    crate::session::apply_loaded_checkpoint(&mut ctx, Ok(Some(valid_cp.clone())));
    assert!(ctx.checkpoint.is_some(), "有效指纹应注入 checkpoint");

    assert!(super::maybe_compact_in_turn(&mut ctx, 3, "sess-e2e").await);
    let fold = ctx.turn_fold_state.fold.as_ref().unwrap();
    let view = fold_history_with_turn(&history, ctx.checkpoint.as_ref(), Some(fold), turn_start);
    assert_eq!(view.messages.len(), 7, "两伪消息 + 本回合 user + 尾部 2 块");
    assert!(
        view.messages[0].content.starts_with(SUMMARY_PREFIX),
        "首条是 checkpoint 伪消息"
    );
    assert!(view.messages[0].content.contains("CP-SUMMARY"));
    assert!(
        view.messages[1].content.starts_with(TURN_SUMMARY_PREFIX),
        "第二条是 turn 伪消息"
    );
    assert!(view.messages[1].content.contains("TURN-SUMMARY"));
    assert_eq!(view.messages[2].content, "TURN-Q", "本回合 user 请求保留");
    assert!(
        !view
            .messages
            .iter()
            .any(|message| message.content == "OLD-Q"),
        "checkpoint 前缀不再发送"
    );

    // ── 指纹失败：回退全量历史，turn 折叠仍生效 ─────────────────────────
    let mut broken = valid_cp.clone();
    broken.boundary_fingerprint = "deadbeefdeadbeef".to_string();
    let mut fallback = test_ctx(history.clone());
    fallback.turn_start_index = turn_start;
    fallback.compaction.target_ratio = 0.60;
    enable_in_turn(&mut fallback);
    let fb_compactor = RecordingCompactor::ok("TURN-SUMMARY");
    attach(&mut fallback, &fb_compactor);
    crate::session::apply_loaded_checkpoint(&mut fallback, Ok(Some(broken)));
    assert!(fallback.checkpoint.is_none(), "指纹不匹配必须回退全量历史");

    assert!(
        super::maybe_compact_in_turn(&mut fallback, 3, "sess-e2e").await,
        "checkpoint 回退后 turn 折叠仍应生效"
    );
    let fb_view = fold_history_with_turn(
        &history,
        fallback.checkpoint.as_ref(),
        fallback.turn_fold_state.fold.as_ref(),
        turn_start,
    );
    assert!(
        fb_view
            .messages
            .iter()
            .any(|message| message.content == "OLD-Q"),
        "回退全量时旧前缀保留"
    );
    assert!(
        fb_view
            .messages
            .iter()
            .any(|message| message.content.starts_with(TURN_SUMMARY_PREFIX)),
        "回退全量时 turn 折叠仍应生成回合伪消息"
    );
    assert!(
        !fb_view
            .messages
            .iter()
            .any(|message| message.content.starts_with(SUMMARY_PREFIX)),
        "回退全量不得残留 checkpoint 伪消息"
    );

    // ── 回合结束无残留：下一回合 ctx 重建，turn_fold_state 归零 ──────────
    let mgr = SessionManager::new(InMemorySessionStore::new());
    let session = mgr.create(Path::new("/tmp"), LlmConfig::default()).unwrap();
    for message in &history {
        mgr.append_message(&session.id, message.clone()).unwrap();
    }
    let trimmer: Arc<dyn crate::context::ContextTrimmer + Send + Sync> = Arc::new(NoopTrimmer);
    let next = mgr.start_loop(&session.id, &trimmer, None, None).unwrap();
    assert_eq!(
        next.turn_fold_state,
        TurnFoldState::default(),
        "下一回合不得继承上一回合的折叠状态"
    );
    let next_view = fold_history_with_turn(
        &next.history,
        next.checkpoint.as_ref(),
        next.turn_fold_state.fold.as_ref(),
        next.turn_start_index,
    );
    assert!(
        !next_view
            .messages
            .iter()
            .any(|message| message.content.starts_with(TURN_SUMMARY_PREFIX)),
        "下一回合视图不得残留回合伪消息"
    );
}

// ── 验收 9：disabled 行为逐字节一致 ──────────────────────────────────────────

#[tokio::test]
async fn e2e_disabled_byte_identical() {
    let mut phases: Vec<Vec<ChatEvent>> = (0..4).map(tool_phase).collect();
    phases.push(final_phase("done"));

    let mut disabled = e2e_policy();
    disabled.enabled = false;
    let compactor = RecordingCompactor::ok("SHOULD-NOT-APPEAR");
    let with_compactor = run_long_turn(
        disabled.clone(),
        Some(compactor.clone()),
        phases.clone(),
        "DISABLED-REQUEST",
    )
    .await;
    let without_compactor = run_long_turn(disabled, None, phases, "DISABLED-REQUEST").await;

    assert_eq!(compactor.calls(), 0, "enabled=false 不得调用摘要执行器");
    assert!(
        !with_compactor
            .sends
            .iter()
            .any(|messages| has_turn_pseudo(messages)),
        "enabled=false 不得出现回合伪消息"
    );
    assert_eq!(
        normalized_sends(&with_compactor.sends),
        normalized_sends(&without_compactor.sends),
        "enabled=false 的请求视图必须与未注入压缩器逐字节一致"
    );
    assert_eq!(
        normalized(&with_compactor.stored),
        normalized(&without_compactor.stored),
        "enabled=false 的落库历史必须与未注入压缩器一致"
    );

    // 状态零变化：直接调用折叠入口也不触碰任何字段。
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    ctx.compaction.in_turn.enabled = false;
    attach(&mut ctx, &compactor);
    let history_before = ctx.history.clone();
    let anchor_before = ctx.anchor_prompt_tokens;
    let pending_before = ctx.pending_append_tokens;
    let state_before = ctx.turn_fold_state.clone();
    let view_before = fold_history_with_turn(
        &ctx.history,
        ctx.checkpoint.as_ref(),
        ctx.turn_fold_state.fold.as_ref(),
        ctx.turn_start_index,
    );

    assert!(!super::maybe_compact_in_turn(&mut ctx, 3, "sess-e2e").await);
    assert_eq!(compactor.calls(), 0);
    assert_eq!(ctx.history, history_before);
    assert_eq!(ctx.anchor_prompt_tokens, anchor_before);
    assert_eq!(ctx.pending_append_tokens, pending_before);
    assert_eq!(ctx.turn_fold_state, state_before);
    assert_eq!(
        fold_history_with_turn(
            &ctx.history,
            ctx.checkpoint.as_ref(),
            ctx.turn_fold_state.fold.as_ref(),
            ctx.turn_start_index,
        ),
        view_before,
        "enabled=false 时发送视图逐字段不变"
    );
}
