//! 回合内压缩（in-turn compaction）集成测试。
//!
//! 覆盖三段：触发判定（3a）、折叠例程（3b）、账本扣减（3c）。

use super::*;
use crate::agent::{AgentKind, AgentLoopContext};
use crate::compaction::{
    CompactionError, InTurnCompactor, InTurnPolicy, InTurnTriggerInput, TurnFold, TurnFoldState,
    TurnSummary, TurnSummaryRequest, evaluate_in_turn_trigger, guards_allow, occupied_tokens,
};
use crate::context::NoopTrimmer;
use crate::message::{Message, Role, ToolCallRequest};
use crate::provider::LlmConfig;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc as StdArc, Mutex as StdMutex};
use tokio_util::sync::CancellationToken;

// ── 测试脚手架 ────────────────────────────────────────────────────────────────

/// 构造测试用 agent loop 上下文（预算小，便于越线）。
fn test_ctx(history: Vec<Message>) -> AgentLoopContext {
    let mut config = LlmConfig::default();
    config.max_context_tokens = 10_000;
    config.max_output_tokens = 1_000;
    let cancel = CancellationToken::new();
    AgentLoopContext {
        session_id: "sess-in-turn".into(),
        history,
        working_dir: PathBuf::from("/tmp"),
        config,
        cancel_token: cancel,
        context_trimmer: StdArc::new(NoopTrimmer),
        global_tx: None,
        permission_rules: None,
        bash_confirm_mode: true,
        agent_kind: AgentKind::Primary,
        depth: 0,
        parent_session_id: "sess-in-turn".into(),
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        next_message_seq: 1,
        checkpoint: None,
        system_tokens_override: None,
        compaction: crate::compaction::CompactionPolicy::default(),
        event_publisher: None,
        turn_start_index: 0,
        turn_fold_state: TurnFoldState::default(),
        in_turn_compactor: None,
    }
}

/// 打开回合内压缩并采用测试友好的保留策略（保留 1 个块）。
fn enable_in_turn(ctx: &mut AgentLoopContext) {
    ctx.compaction.in_turn.enabled = true;
    ctx.compaction.in_turn.keep_recent_iterations = 1;
}

fn msg(role: Role, content: &str, tokens: u32, id: u64) -> Message {
    let mut msg = match role {
        Role::User => Message::user(content),
        Role::Assistant => Message::assistant(content),
        Role::Tool => Message::tool(content, format!("call-{id}")),
        Role::System => Message::system(content),
    };
    msg.message_id = id;
    msg.estimated_tokens = tokens;
    msg
}

fn assistant_with_calls(id: u64, call_id: &str, tokens: u32) -> Message {
    let mut msg = Message::assistant("step");
    msg.message_id = id;
    msg.tool_calls = Some(vec![ToolCallRequest {
        id: call_id.to_string(),
        name: "read_file".to_string(),
        arguments: "{}".to_string(),
    }]);
    msg.estimated_tokens = tokens;
    msg
}

fn tool_result(id: u64, call_id: &str, tokens: u32) -> Message {
    let mut msg = Message::tool("output", call_id);
    msg.message_id = id;
    msg.tool_name = Some("read_file".to_string());
    msg.estimated_tokens = tokens;
    msg
}

/// 一个 iteration 块：assistant(tool_calls) + 对应 tool 结果。
fn block(base_id: u64, total_tokens: u32) -> Vec<Message> {
    let call_id = format!("call-{base_id}");
    vec![
        assistant_with_calls(base_id, &call_id, total_tokens / 2),
        tool_result(base_id + 1, &call_id, total_tokens - total_tokens / 2),
    ]
}

/// 本回合历史：user 请求（10 token）+ N 个块。
fn turn_history(blocks: usize, tokens_per_block: u32) -> Vec<Message> {
    let mut history = vec![msg(Role::User, "TURN REQUEST", 10, 1)];
    let mut id = 2;
    for _ in 0..blocks {
        history.extend(block(id, tokens_per_block));
        id += 2;
    }
    history
}

/// 追加 N 个块，返回新的 base_id。
fn append_blocks(history: &mut Vec<Message>, blocks: usize, tokens_per_block: u32) -> u64 {
    let mut id = history.iter().map(|m| m.message_id).max().unwrap_or(0) + 1;
    for _ in 0..blocks {
        history.extend(block(id, tokens_per_block));
        id += 2;
    }
    id
}

/// 记录调用次数与请求的摘要执行器。
struct RecordingCompactor {
    calls: AtomicUsize,
    requests: StdMutex<Vec<TurnSummaryRequest>>,
    fail_with: Option<CompactionError>,
    cancel_on_call: bool,
    summary: String,
}

impl RecordingCompactor {
    fn ok(summary: &str) -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: None,
            cancel_on_call: false,
            summary: summary.to_string(),
        })
    }

    fn failing(err: CompactionError) -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: Some(err),
            cancel_on_call: false,
            summary: String::new(),
        })
    }

    fn cancelling() -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: None,
            cancel_on_call: true,
            summary: String::new(),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn requests(&self) -> Vec<TurnSummaryRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl InTurnCompactor for RecordingCompactor {
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        cancel: &CancellationToken,
    ) -> Result<TurnSummary, CompactionError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(request);
        if self.cancel_on_call {
            cancel.cancel();
            return Err(CompactionError::Cancelled);
        }
        match &self.fail_with {
            Some(err) => Err(err.clone()),
            None => Ok(TurnSummary {
                text: self.summary.clone(),
                input_tokens: 10,
                output_tokens: 5,
            }),
        }
    }
}

fn attach(ctx: &mut AgentLoopContext, compactor: &StdArc<RecordingCompactor>) {
    let injected: StdArc<dyn InTurnCompactor + Send + Sync> = compactor.clone();
    ctx.in_turn_compactor = Some(injected);
}

fn policy_for_tests() -> InTurnPolicy {
    InTurnPolicy {
        enabled: true,
        apply_to_sub_agents: true,
        trigger_ratio: 0.80,
        min_iteration: 3,
        keep_recent_iterations: 1,
        max_per_turn: 2,
        max_summary_tokens: 1500,
        failure_cooldown_iterations: 5,
    }
}

// ── 3a：触发判定 ──────────────────────────────────────────────────────────────

#[test]
fn trigger_matrix_guards() {
    let policy = policy_for_tests();
    let state = TurnFoldState::default();

    // 基线：全部通过。
    assert!(guards_allow(&policy, true, false, 3, &state));

    // 未注入 compactor。
    assert!(!guards_allow(&policy, false, false, 3, &state));

    // enabled = false。
    let mut disabled = policy.clone();
    disabled.enabled = false;
    assert!(!guards_allow(&disabled, true, false, 3, &state));

    // iteration < min_iteration。
    assert!(!guards_allow(&policy, true, false, 2, &state));

    // 次数用尽。
    let done = TurnFoldState {
        compactions_done: policy.max_per_turn,
        ..Default::default()
    };
    assert!(!guards_allow(&policy, true, false, 5, &done));

    // 失败冷却中（4 + 5 = 9 才解除）。
    let failed = TurnFoldState {
        last_failure_iteration: Some(4),
        ..Default::default()
    };
    assert!(!guards_allow(&policy, true, false, 8, &failed));
    assert!(guards_allow(&policy, true, false, 9, &failed));

    // 子 agent 开关（主 agent 不受影响）。
    let mut sub_off = policy.clone();
    sub_off.apply_to_sub_agents = false;
    assert!(!guards_allow(&sub_off, true, true, 3, &state));
    assert!(guards_allow(&sub_off, true, false, 3, &state));
}

#[test]
fn guards_active_before_first_success() {
    let policy = policy_for_tests();
    // 首次成功折叠前 fold 为 None，但守卫已生效。
    let mut state = TurnFoldState::default();
    assert!(state.fold.is_none());
    assert!(guards_allow(&policy, true, false, 3, &state));

    // 失败冷却独立于 fold 存在。
    state.last_failure_iteration = Some(3);
    assert!(state.fold.is_none());
    assert!(!guards_allow(&policy, true, false, 4, &state));

    // 次数计数独立于 fold 存在。
    let done = TurnFoldState {
        compactions_done: policy.max_per_turn,
        ..Default::default()
    };
    assert!(done.fold.is_none());
    assert!(!guards_allow(&policy, true, false, 10, &done));
}

#[test]
fn occupied_uses_ledger_with_reclaim() {
    // occupied = anchor + pending − 净回收 + summary_tokens。
    let fold = TurnFold {
        up_to_index: 7,
        summary: "OLD".into(),
        summary_tokens: 100,
        reclaimed_tokens: 1_000,
    };
    let occupied = occupied_tokens(Some(8_000), 500, Some(&fold), 0);
    assert_eq!(occupied, 8_000 + 500 - 1_000 + 100);

    let policy = policy_for_tests();
    let state = TurnFoldState {
        fold: Some(fold),
        ..Default::default()
    };
    let input = InTurnTriggerInput {
        policy: &policy,
        compactor_injected: true,
        is_sub_agent: false,
        iteration: 3,
        state: &state,
        anchor_prompt_tokens: Some(8_000),
        pending_append_tokens: 500,
        view_tokens: 0,
        available_tokens: 9_000,
    };

    // 折叠后 7_600 > 9_000 × 0.80 = 7_200 → 触发。
    let decision = evaluate_in_turn_trigger(&input);
    assert_eq!(decision.occupied, 7_600);
    assert_eq!(decision.trigger_line, 7_200);
    assert!(decision.triggered, "净回收后仍越线应触发");
}

#[test]
fn no_trigger_below_ratio() {
    let policy = policy_for_tests();
    let state = TurnFoldState::default();
    let input = InTurnTriggerInput {
        policy: &policy,
        compactor_injected: true,
        is_sub_agent: false,
        iteration: 3,
        state: &state,
        anchor_prompt_tokens: Some(7_200),
        pending_append_tokens: 0,
        view_tokens: 0,
        available_tokens: 9_000,
    };
    let decision = evaluate_in_turn_trigger(&input);
    assert_eq!(decision.occupied, decision.trigger_line);
    assert!(!decision.triggered, "等于触发线不触发（严格大于）");
}

#[tokio::test]
async fn cancel_check_precedes() {
    let compactor = RecordingCompactor::ok("SUMMARY");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);
    ctx.cancel_token.cancel();

    let triggered = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(!triggered);
    assert_eq!(compactor.calls(), 0, "已取消时不得发起摘要调用");
    assert!(ctx.turn_fold_state.fold.is_none());
}
