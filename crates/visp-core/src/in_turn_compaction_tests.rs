//! 回合内压缩（in-turn compaction）集成测试。
//!
//! 覆盖三段：触发判定（3a）、折叠例程（3b）、账本扣减（3c）。

use super::*;
use crate::agent::{AgentKind, AgentLoopContext};
use crate::compaction::{
    CompactionEcho, CompactionError, EchoTranscript, InTurnCompactor, InTurnPolicy,
    InTurnTriggerInput, TURN_SUMMARY_PREFIX, TurnFold, TurnFoldState, TurnSummary,
    TurnSummaryRequest, deduct_ledger, evaluate_in_turn_trigger, guards_allow, occupied_tokens,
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
pub(super) fn test_ctx(history: Vec<Message>) -> AgentLoopContext {
    let config = LlmConfig {
        max_context_tokens: 10_000,
        max_output_tokens: 1_000,
        ..Default::default()
    };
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
        in_turn_echo: None,
    }
}

/// 打开回合内压缩并采用测试友好的保留策略（保留 1 个块）。
pub(super) fn enable_in_turn(ctx: &mut AgentLoopContext) {
    ctx.compaction.in_turn.enabled = true;
    ctx.compaction.in_turn.keep_recent_iterations = 1;
}

pub(super) fn msg(role: Role, content: &str, tokens: u32, id: u64) -> Message {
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
pub(super) fn block(base_id: u64, total_tokens: u32) -> Vec<Message> {
    let call_id = format!("call-{base_id}");
    vec![
        assistant_with_calls(base_id, &call_id, total_tokens / 2),
        tool_result(base_id + 1, &call_id, total_tokens - total_tokens / 2),
    ]
}

/// 本回合历史：user 请求（10 token）+ N 个块。
pub(super) fn turn_history(blocks: usize, tokens_per_block: u32) -> Vec<Message> {
    let mut history = vec![msg(Role::User, "TURN REQUEST", 10, 1)];
    let mut id = 2;
    for _ in 0..blocks {
        history.extend(block(id, tokens_per_block));
        id += 2;
    }
    history
}

/// 追加 N 个块，返回新的 base_id。
pub(super) fn append_blocks(
    history: &mut Vec<Message>,
    blocks: usize,
    tokens_per_block: u32,
) -> u64 {
    let mut id = history.iter().map(|m| m.message_id).max().unwrap_or(0) + 1;
    for _ in 0..blocks {
        history.extend(block(id, tokens_per_block));
        id += 2;
    }
    id
}

/// 记录调用次数与请求的摘要执行器。
pub(super) struct RecordingCompactor {
    calls: AtomicUsize,
    requests: StdMutex<Vec<TurnSummaryRequest>>,
    fail_with: Option<CompactionError>,
    cancel_on_call: bool,
    /// 按调用序号返回的摘要文本；调用次数超出时复用最后一条。
    summaries: Vec<String>,
}

impl RecordingCompactor {
    pub(super) fn ok(summary: &str) -> StdArc<Self> {
        Self::sequence(&[summary])
    }

    pub(super) fn sequence(summaries: &[&str]) -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: None,
            cancel_on_call: false,
            summaries: summaries.iter().map(|text| (*text).to_string()).collect(),
        })
    }

    pub(super) fn failing(err: CompactionError) -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: Some(err),
            cancel_on_call: false,
            summaries: Vec::new(),
        })
    }

    pub(super) fn cancelling() -> StdArc<Self> {
        StdArc::new(Self {
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            fail_with: None,
            cancel_on_call: true,
            summaries: Vec::new(),
        })
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn requests(&self) -> Vec<TurnSummaryRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl InTurnCompactor for RecordingCompactor {
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        cancel: &CancellationToken,
        _echo: Option<&dyn CompactionEcho>,
    ) -> Result<TurnSummary, CompactionError> {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(request);
        if self.cancel_on_call {
            cancel.cancel();
            return Err(CompactionError::Cancelled);
        }
        match &self.fail_with {
            Some(err) => Err(err.clone()),
            None => {
                let text = self
                    .summaries
                    .get(index)
                    .or_else(|| self.summaries.last())
                    .cloned()
                    .unwrap_or_default();
                Ok(TurnSummary {
                    text,
                    input_tokens: 10,
                    output_tokens: 5,
                })
            }
        }
    }
}

pub(super) fn attach(ctx: &mut AgentLoopContext, compactor: &StdArc<RecordingCompactor>) {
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
    // 折叠成功后账本按净回收扣减：8_000 + 500 − (1_000 − 100) = 7_600。
    let (anchor, pending) = deduct_ledger(Some(8_000), 500, 1_000, 0, 100);
    assert_eq!(anchor, Some(7_600));
    assert_eq!(pending, 0);
    assert_eq!(occupied_tokens(anchor, pending, 0), 7_600);

    let policy = policy_for_tests();
    let state = TurnFoldState {
        fold: Some(TurnFold {
            up_to_index: 7,
            summary: "OLD".into(),
            summary_tokens: 100,
            reclaimed_tokens: 1_000,
        }),
        ..Default::default()
    };
    let input = InTurnTriggerInput {
        policy: &policy,
        compactor_injected: true,
        is_sub_agent: false,
        iteration: 3,
        state: &state,
        anchor_prompt_tokens: anchor,
        pending_append_tokens: pending,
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

#[tokio::test]
async fn trigger_short_circuits_without_compactor() {
    // 默认策略开启但未装配执行器：触发判定短路为 false，不报错、不折叠（P2-21）。
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.compaction.in_turn = InTurnPolicy::default();
    assert!(ctx.compaction.in_turn.enabled, "默认策略应为开");
    assert!(ctx.in_turn_compactor.is_none());

    let triggered = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(!triggered);
    assert!(ctx.turn_fold_state.fold.is_none());
    assert_eq!(ctx.turn_fold_state.compactions_done, 0);
}

// ── 3b：折叠例程 ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn fold_success_updates_state() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    let folded = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(folded, "越线且守卫通过时应折叠");
    assert_eq!(compactor.calls(), 1);
    let fold = ctx.turn_fold_state.fold.as_ref().expect("fold 应存在");
    assert_eq!(fold.up_to_index, 7, "保留最后 1 个完整块");
    assert_eq!(fold.reclaimed_tokens, 6_000, "被折叠 3 个块 × 2000");
    assert_eq!(fold.summary_tokens, 3);
    assert_eq!(ctx.turn_fold_state.compactions_done, 1);

    // 下一 iteration 的视图：回合摘要伪消息 + 本回合未折叠部分（user 请求 + 尾部块）。
    let view = crate::compaction::fold_history_with_turn(
        &ctx.history,
        None,
        ctx.turn_fold_state.fold.as_ref(),
        ctx.turn_start_index,
    );
    assert_eq!(
        view.messages[0].content,
        format!("{TURN_SUMMARY_PREFIX}\nSUMMARY-1")
    );
    assert_eq!(view.messages[1].content, "TURN REQUEST");
    assert_eq!(
        view.messages.len(),
        1 + 1 + 2,
        "伪消息 + 本回合 user + 尾部 1 块"
    );
}

#[tokio::test]
async fn failure_enters_cooldown() {
    let compactor = RecordingCompactor::failing(CompactionError::Provider("boom".into()));
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    let folded = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(!folded, "摘要失败只放弃本次折叠");
    assert_eq!(compactor.calls(), 1);
    assert!(ctx.turn_fold_state.fold.is_none());
    assert_eq!(ctx.turn_fold_state.compactions_done, 0);
    assert_eq!(ctx.turn_fold_state.last_failure_iteration, Some(3));

    // 冷却期内（3 + 5 = 8 才解除）不再调用摘要。
    assert!(!maybe_compact_in_turn(&mut ctx, 4, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 1, "冷却中不得重复调用摘要");

    // 冷却结束后的 iteration 允许重试（仍失败则刷新失败点）。
    assert!(!maybe_compact_in_turn(&mut ctx, 8, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 2);
    assert_eq!(ctx.turn_fold_state.last_failure_iteration, Some(8));
}

#[tokio::test]
async fn no_cut_point_aborts() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(vec![msg(Role::User, "ONLY REQUEST", 8_000, 1)]);
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    let folded = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(!folded);
    assert_eq!(compactor.calls(), 0, "无切割点不得调用摘要");
    assert!(ctx.turn_fold_state.fold.is_none());
    assert_eq!(ctx.turn_fold_state.last_failure_iteration, None);
}

#[tokio::test]
async fn second_fold_chains_prev_summary() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);
    append_blocks(&mut ctx.history, 5, 2_000);

    assert!(maybe_compact_in_turn(&mut ctx, 4, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 2);

    let requests = compactor.requests();
    assert_eq!(requests[0].prev_turn_summary, None);
    assert_eq!(
        requests[1].prev_turn_summary.as_deref(),
        Some("SUMMARY-1"),
        "二次折叠输入必须带上一份回合摘要"
    );
    assert!(
        requests[1].segment.contains("SUMMARY-1"),
        "上一份摘要应置于摘要输入首部"
    );

    let fold = ctx.turn_fold_state.fold.as_ref().expect("fold 应存在");
    assert_eq!(fold.up_to_index, 17);
    assert_eq!(fold.reclaimed_tokens, 16_000, "reclaimed 为累计值");
    assert_eq!(ctx.turn_fold_state.compactions_done, 2);

    // 视图只有一份（最新的）回合摘要伪消息。
    let view = crate::compaction::fold_history_with_turn(
        &ctx.history,
        None,
        ctx.turn_fold_state.fold.as_ref(),
        ctx.turn_start_index,
    );
    let pseudo_count = view
        .messages
        .iter()
        .filter(|message| message.content.starts_with(TURN_SUMMARY_PREFIX))
        .count();
    assert_eq!(pseudo_count, 1);
}

#[tokio::test]
async fn request_target_tokens_matches_fold_budget() {
    // P1-6：摘要提示预算收紧到 `min(max_summary_tokens, segment − deficit)`，
    // 不再直接使用配置值。turn_history(4, 2000)：占用 8010，available 9000，
    // 切割目标 9000 × target_ratio(0.30) = 2700 → deficit 5310；切割点 7 的
    // 段长 6000（前 3 块）→ 预算 690，远小于配置上界 10000。
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    ctx.compaction.in_turn.max_summary_tokens = 10_000;
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);

    let requests = compactor.requests();
    let request = &requests[0];
    assert_eq!(request.target_tokens, 690);
    assert!(
        request.target_tokens < ctx.compaction.in_turn.max_summary_tokens,
        "提示预算必须按折叠缺口收紧，而不是照搬配置上界"
    );
}

#[tokio::test]
async fn history_and_db_unchanged() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let history_before = turn_history(4, 2_000);
    let mut ctx = test_ctx(history_before.clone());
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);

    // 折叠是临时性的：内存 history 与落库消息不变（例程不触碰 SessionManager）。
    assert_eq!(ctx.history, history_before);
    assert!(
        !ctx.history
            .iter()
            .any(|message| message.content.starts_with(TURN_SUMMARY_PREFIX)),
        "摘要伪消息不得写入真实 history"
    );
}

#[tokio::test]
async fn sub_agent_turn_start_zero() {
    // apply_to_sub_agents = false：子 agent 整体跳过。
    let skipped = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.agent_kind = AgentKind::Sub;
    ctx.turn_start_index = 0;
    enable_in_turn(&mut ctx);
    ctx.compaction.in_turn.apply_to_sub_agents = false;
    attach(&mut ctx, &skipped);

    assert!(!maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);
    assert_eq!(skipped.calls(), 0);

    // apply_to_sub_agents = true：turn_start=0，初始 prompt 永不折叠。
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.agent_kind = AgentKind::Sub;
    ctx.turn_start_index = 0;
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);
    let request = &compactor.requests()[0];
    assert_eq!(request.turn_user_request, "TURN REQUEST");
    let fold = ctx.turn_fold_state.fold.as_ref().expect("fold 应存在");
    assert!(fold.up_to_index > 0, "初始 prompt（index 0）不得折叠");
    assert!(
        !request.segment.contains("[0] user"),
        "初始 prompt 不进入待折叠区间"
    );
}

#[tokio::test]
async fn cancel_during_summary() {
    let compactor = RecordingCompactor::cancelling();
    let mut ctx = test_ctx(turn_history(4, 2_000));
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    let folded = maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await;

    assert!(!folded, "摘要中取消应立即失败返回");
    assert_eq!(compactor.calls(), 1);
    assert!(ctx.cancel_token.is_cancelled());
    assert!(ctx.turn_fold_state.fold.is_none());
    assert_eq!(ctx.turn_fold_state.compactions_done, 0);
    assert_eq!(
        ctx.turn_fold_state.last_failure_iteration, None,
        "取消不写任何状态（不计入失败冷却）"
    );
}

// ── 3c：账本扣减 ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn deduct_pending_first_then_anchor() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.anchor_prompt_tokens = Some(7_000);
    ctx.pending_append_tokens = 1_000;
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);

    // 账本 8_000；净回收 = 折叠 6_000 − 摘要 3 = 5_997。
    // 先扣 pending 1_000，剩余 4_997 扣锚点（7_000 → 2_003）。
    assert_eq!(ctx.pending_append_tokens, 0);
    assert_eq!(ctx.anchor_prompt_tokens, Some(2_003));
    assert_eq!(
        ctx.anchor_prompt_tokens.unwrap(),
        8_000 - (6_000 - 3),
        "总计扣减 = 净回收量"
    );
}

#[tokio::test]
async fn no_anchor_no_deduction() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.pending_append_tokens = 123;
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);

    // 无锚点：占用按折叠后视图整段估算，账本不发生扣减。
    assert_eq!(ctx.anchor_prompt_tokens, None);
    assert_eq!(ctx.pending_append_tokens, 123);
    assert!(ctx.turn_fold_state.fold.is_some());
}

#[tokio::test]
async fn second_fold_net_change() {
    let second_summary = "SECOND-SUMMARY-IS-LONGER-THAN-THE-FIRST";
    let compactor = RecordingCompactor::sequence(&["SUMMARY-1", second_summary]);
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.anchor_prompt_tokens = Some(50_000);
    ctx.pending_append_tokens = 1_000;
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);
    append_blocks(&mut ctx.history, 5, 2_000);
    assert!(maybe_compact_in_turn(&mut ctx, 4, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 2);

    // 首次：51_000 − (6_000 − S1)；
    // 二次：− 10_000 + (S2 − S1)（旧摘要被替换而非叠加）。
    // 合计 = 35_000 + S2。
    let s2 = u64::from(crate::message::estimate_tokens(second_summary));
    let ledger = ctx.anchor_prompt_tokens.unwrap() + ctx.pending_append_tokens as u64;
    assert_eq!(ledger, 35_000 + s2);
}

#[tokio::test]
async fn can_retrigger_after_deduction() {
    let compactor = RecordingCompactor::ok("SUMMARY-1");
    let mut ctx = test_ctx(turn_history(4, 2_000));
    ctx.anchor_prompt_tokens = Some(80_000);
    enable_in_turn(&mut ctx);
    attach(&mut ctx, &compactor);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 1);
    assert!(
        ctx.anchor_prompt_tokens.unwrap() > 7_200,
        "扣减后仍越线才允许再次触发"
    );

    // 扣减后仍越线 → 下一 iteration 可再次折叠。
    append_blocks(&mut ctx.history, 5, 2_000);
    assert!(maybe_compact_in_turn(&mut ctx, 4, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 2);
    assert_eq!(ctx.turn_fold_state.compactions_done, 2);

    // max_per_turn 用尽后不再触发（即使占用仍越线）。
    assert!(!maybe_compact_in_turn(&mut ctx, 5, "sess-in-turn").await);
    assert_eq!(compactor.calls(), 2);
}

// ── 3d：回显出口按会话上下文携带（P0-3）──────────────────────────────────────

#[derive(Default)]
struct EchoRecorder {
    deltas: StdMutex<Vec<String>>,
    finished: StdMutex<bool>,
}

#[async_trait::async_trait]
impl CompactionEcho for EchoRecorder {
    async fn system(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    async fn user(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    async fn assistant_delta(&self, text: &str) -> Result<(), String> {
        self.deltas.lock().unwrap().push(text.to_string());
        Ok(())
    }

    async fn finish_assistant(&self) -> Result<(), String> {
        *self.finished.lock().unwrap() = true;
        Ok(())
    }

    fn transcript(&self) -> EchoTranscript {
        EchoTranscript::default()
    }
}

/// 把本回合 user 请求写进收到的 echo，并延迟写回以强制并发交错。
struct EchoingCompactor;

#[async_trait::async_trait]
impl InTurnCompactor for EchoingCompactor {
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        _cancel: &CancellationToken,
        echo: Option<&dyn CompactionEcho>,
    ) -> Result<TurnSummary, CompactionError> {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        if let Some(echo) = echo {
            echo.assistant_delta(&request.turn_user_request)
                .await
                .unwrap();
            echo.finish_assistant().await.unwrap();
        }
        Ok(TurnSummary {
            text: format!("S-{}", request.turn_user_request),
            input_tokens: 1,
            output_tokens: 1,
        })
    }
}

fn ctx_with_echo(session: &str, user_request: &str) -> (AgentLoopContext, StdArc<EchoRecorder>) {
    let mut history = turn_history(4, 2_000);
    history[0].content = user_request.to_string();
    let mut ctx = test_ctx(history);
    ctx.session_id = session.to_string();
    enable_in_turn(&mut ctx);
    let echo = StdArc::new(EchoRecorder::default());
    ctx.in_turn_echo = Some(echo.clone());
    let compactor: StdArc<dyn InTurnCompactor + Send + Sync> = StdArc::new(EchoingCompactor);
    ctx.in_turn_compactor = Some(compactor);
    (ctx, echo)
}

#[tokio::test]
async fn echo_slots_isolated_between_sessions() {
    let (mut ctx_a, echo_a) = ctx_with_echo("sess-a", "SESSION-A");
    let (mut ctx_b, echo_b) = ctx_with_echo("sess-b", "SESSION-B");

    let (folded_a, folded_b) = tokio::join!(
        maybe_compact_in_turn(&mut ctx_a, 3, "sess-a"),
        maybe_compact_in_turn(&mut ctx_b, 3, "sess-b"),
    );

    assert!(folded_a && folded_b, "两个会话都应完成回合内折叠");
    assert_eq!(
        echo_a.deltas.lock().unwrap().as_slice(),
        ["SESSION-A"],
        "A 的回显只能收到 A 会话的摘要流"
    );
    assert_eq!(
        echo_b.deltas.lock().unwrap().as_slice(),
        ["SESSION-B"],
        "B 的回显只能收到 B 会话的摘要流"
    );
    assert!(*echo_a.finished.lock().unwrap(), "A 的摘要块应正常收束");
    assert!(*echo_b.finished.lock().unwrap(), "B 的摘要块应正常收束");
}

#[tokio::test]
async fn slot_cleaned_after_turn() {
    let (mut ctx, echo) = ctx_with_echo("sess-a", "SESSION-A");
    let weak = StdArc::downgrade(&echo);
    drop(echo);

    assert!(maybe_compact_in_turn(&mut ctx, 3, "sess-a").await);
    assert!(weak.upgrade().is_some(), "回合进行中 ctx 持有 echo");

    // 回合结束 = ctx 栈展开：echo 由所有权释放，无需显式清理。
    drop(ctx);
    assert!(
        weak.upgrade().is_none(),
        "回合结束后不得残留 echo（无泄漏）"
    );
}
