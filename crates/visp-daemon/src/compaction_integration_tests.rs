//! 压缩端到端用例（计划步骤 8 验收项 1/2/3/7）。
//!
//! 与 `compaction_trigger_tests.rs` 不同，这里**不构造 `AgentLoopContext`
//! 字面量**，而是走真实装配链路：
//!
//! `SqliteSessionStore`（真实 SQLite 文件）→ `SessionManager::start_loop`
//! → [`maybe_compact_at_turn_start`]（真实 checkpoint 读写，不再用内存替身）
//! → `finish_loop` / 再次 `start_loop`（模拟下一回合的恢复注入）。
//!
//! 覆盖：
//! 1. 未达阈值不触发压缩，也不写 checkpoint；
//! 2. 超阈值触发压缩并落库，折叠视图首条为摘要伪消息；
//! 3. 下一回合从 SQLite 恢复 checkpoint（`start_loop` 注入路径）；
//! 7. 压缩失败进入冷却，冷却期内不再调用 provider。

use std::path::Path;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use futures::{Stream, stream};
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplate};
use visp_core::agent::AgentKind;
use visp_core::compaction::{
    CheckpointStore, CompactionCheckpoint, CompactionPolicy, SUMMARY_PREFIX, fold_history,
};
use visp_core::context::NoopTrimmer;
use visp_core::error::{LlmError, SessionError};
use visp_core::message::{Message, ToolDefinition};
use visp_core::prompt::PromptBuilder;
use visp_core::provider::{ChatEvent, LlmProvider};
use visp_core::session::{SessionManager, SessionStatus};
use visp_db::SqliteSessionStore;

use crate::compaction_trigger::{
    TriggerOutcome, maybe_compact_at_turn_start, maybe_compact_at_turn_start_with_echo,
    measure_trigger,
};
use crate::compactor::{CompactionEcho, CompactionGuard, EchoTranscript};

// ── provider 替身 ─────────────────────────────────────────────────────────

/// 每次调用都返回同一段摘要文本（或固定错误），并记录调用次数。
struct ScriptedProvider {
    reply: Result<String, LlmError>,
    calls: AtomicUsize,
    seen: Mutex<Vec<String>>,
}

impl ScriptedProvider {
    fn summary(text: &str) -> Self {
        Self {
            reply: Ok(text.to_string()),
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn failing() -> Self {
        Self {
            reply: Err(LlmError::Stream("boom".into())),
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_prompt(&self) -> String {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }
}

#[async_trait]
impl LlmProvider for ScriptedProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        _tools: &[ToolDefinition],
        _config: &LlmConfig,
        _cancel: &CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(
            messages
                .iter()
                .map(|message| message.content.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        );

        match &self.reply {
            Err(error) => Err(match error {
                LlmError::Stream(message) => LlmError::Stream(message.clone()),
                other => LlmError::Stream(format!("{other:?}")),
            }),
            Ok(text) => {
                let events = vec![Ok(ChatEvent::TextDelta(text.clone())), Ok(ChatEvent::Done)];
                Ok(Box::pin(stream::iter(events)))
            }
        }
    }
}

/// 记录压缩回显三段内容的测试 sink（不发送任何帧）。
#[derive(Default)]
struct CapturingEcho {
    transcript: Mutex<EchoTranscript>,
}

#[async_trait]
impl CompactionEcho for CapturingEcho {
    async fn system(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().system = text.to_string();
        Ok(())
    }

    async fn user(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().user = text.to_string();
        Ok(())
    }

    async fn assistant_delta(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().assistant.push_str(text);
        Ok(())
    }

    fn transcript(&self) -> EchoTranscript {
        self.transcript.lock().unwrap().clone()
    }
}

// ── 真实装配链路 ──────────────────────────────────────────────────────────

fn session_config() -> LlmConfig {
    LlmConfig {
        model: "session-model".into(),
        provider: Some("session-provider".into()),
        max_context_tokens: 200,
        max_output_tokens: 50,
        ..Default::default()
    }
}

fn policy() -> CompactionPolicy {
    CompactionPolicy {
        enabled: true,
        trigger_ratio: 0.5,
        target_ratio: 0.3,
        keep_recent_turns: 2,
        max_summary_tokens: 200,
        timeout_secs: 1,
        failure_cooldown_turns: 3,
        summary_provider: None,
        summary_model: None,
        summary_max_context_tokens: 0,
    }
}

fn turn_messages(turns: usize) -> Vec<Message> {
    let mut history = Vec::new();
    for _ in 0..turns {
        history.push(Message::user("u".repeat(40)));
        history.push(Message::assistant("a".repeat(40)));
    }
    history
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: String,
    cwd: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.db");
        let cwd = dir.path().join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        Self {
            _dir: dir,
            path: path.to_str().unwrap().to_string(),
            cwd,
        }
    }

    /// 新建 manager、建会话并写入历史。
    fn seed(&self, turns: usize) -> (SessionManager, String) {
        self.seed_with(turns, session_config())
    }

    /// 同 [`Self::seed`]，但使用调用方给定的会话 LLM 配置（自定义上下文窗口）。
    fn seed_with(&self, turns: usize, config: LlmConfig) -> (SessionManager, String) {
        let store = SqliteSessionStore::open(&self.path).unwrap();
        let manager = SessionManager::new(store);
        let session = manager.create(&self.cwd, config).unwrap();
        for message in turn_messages(turns) {
            manager.append_message(&session.id, message).unwrap();
        }
        (manager, session.id)
    }

    fn reopen(&self) -> SessionManager {
        SessionManager::new(SqliteSessionStore::open(&self.path).unwrap())
    }
}

fn start(ctx: &mut visp_core::agent::AgentLoopContext) {
    // 会话配置的 `[compaction]` 在 daemon 侧由配置节注入，这里直接覆盖策略。
    ctx.compaction = policy();
}

fn trimmer() -> std::sync::Arc<dyn visp_core::context::ContextTrimmer + Send + Sync> {
    std::sync::Arc::new(NoopTrimmer)
}

// ── 用例 ─────────────────────────────────────────────────────────────────

/// 验收 1：未达阈值 → 不压缩、不写库，但仍注入 system token 真值。
#[tokio::test]
async fn end_to_end_below_trigger_keeps_history_and_db_empty() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(2);
    let provider = ScriptedProvider::summary("should-not-be-used");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();

    let mut ctx = manager
        .start_loop(&id, &trimmer, None, None)
        .expect("start_loop");
    start(&mut ctx);

    let outcome = maybe_compact_at_turn_start(
        &mut ctx,
        &provider,
        &manager,
        &SummaryTemplate::builtin(),
        Some(10),
        &guard,
    )
    .await;

    assert_eq!(outcome, TriggerOutcome::BelowTrigger);
    assert_eq!(provider.calls(), 0, "未触发时不得调用 provider");
    assert!(ctx.checkpoint.is_none(), "未触发时不得设置 checkpoint");
    assert_eq!(ctx.system_tokens_override, Some(10));
    assert_eq!(ctx.history.len(), 4, "全量 history 不受压缩影响");

    let checkpoints: Vec<_> = manager.list_checkpoints(&id).unwrap().into_iter().collect();
    assert!(checkpoints.is_empty(), "未触发时不得写 checkpoint 表");

    manager.finish_loop(&id, SessionStatus::Idle).unwrap();
    let restored = fixture.reopen();
    assert!(
        restored.get_messages(&id).unwrap().len() == 4,
        "SQLite 中保留全量原始消息"
    );
}

/// 验收 2 + 3：超阈值 → 压缩落库；下一回合 `start_loop` 从 SQLite 恢复 checkpoint。
#[tokio::test]
async fn end_to_end_compaction_persists_and_restores_next_turn() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(6);
    let provider = ScriptedProvider::summary("compacted summary");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();

    // 第一回合：触发压缩。
    let mut ctx = manager.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut ctx);
    let outcome = maybe_compact_at_turn_start(
        &mut ctx,
        &provider,
        &manager,
        &SummaryTemplate::builtin(),
        Some(0),
        &guard,
    )
    .await;

    let up_to_index = match outcome {
        TriggerOutcome::Compacted { checkpoint, .. } => {
            assert_eq!(checkpoint.summary, "compacted summary");
            checkpoint.up_to_index
        }
        other => panic!("expected Compacted, got {other:?}"),
    };
    assert_eq!(provider.calls(), 1);
    assert_eq!(ctx.history.len(), 12, "压缩不裁剪内存 history");

    // 折叠视图首条必须是摘要伪消息，且保留最近若干条原文。
    let folded = fold_history(&ctx.history, ctx.checkpoint.as_ref());
    let first = folded.messages.first().expect("folded view non-empty");
    assert!(
        first.content.starts_with(SUMMARY_PREFIX),
        "首条应为摘要：{}",
        first.content
    );
    assert!(folded.messages.len() < ctx.history.len());

    // checkpoint 已真实落库。
    let persisted = manager.latest_checkpoint(&id).unwrap().expect("checkpoint");
    assert_eq!(persisted.up_to_index, up_to_index);
    assert_eq!(persisted.summary, "compacted summary");

    manager.finish_loop(&id, SessionStatus::Idle).unwrap();
    drop(manager);

    // 第二回合：新 manager（重开同一 DB）从 checkpoint 表恢复。
    let reopened = fixture.reopen();
    let mut next = reopened.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut next);

    let restored = next.checkpoint.clone().expect("checkpoint restored");
    assert_eq!(restored.up_to_index, up_to_index);
    assert_eq!(restored.summary, "compacted summary");
    assert_eq!(next.history.len(), 12, "恢复后 history 仍是全量");

    let folded = fold_history(&next.history, next.checkpoint.as_ref());
    assert!(folded.messages[0].content.starts_with(SUMMARY_PREFIX));
}

/// 自动压缩回显：成功后在 DB 新增三条 `skip_context = true` 的消息，
/// 且下一次发给模型的请求不含它们。
#[tokio::test]
async fn end_to_end_compaction_echo_persists_but_is_not_sent() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(6);
    let provider = ScriptedProvider::summary("echoed summary");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();
    let echo = CapturingEcho::default();

    let mut ctx = manager.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut ctx);
    let outcome = maybe_compact_at_turn_start_with_echo(
        &mut ctx,
        &provider,
        &manager,
        &SummaryTemplate::builtin(),
        Some(0),
        &guard,
        Some(&echo),
        Some(&manager),
    )
    .await;
    assert!(
        matches!(outcome, TriggerOutcome::Compacted { .. }),
        "expected Compacted, got {outcome:?}"
    );

    let transcript = echo.transcript();
    assert!(!transcript.system.is_empty());
    assert!(!transcript.user.is_empty());
    assert_eq!(transcript.assistant, "echoed summary");

    // 内存 history 与 DB 一致：12 条原始 + 3 条回显。
    assert_eq!(ctx.history.len(), 15);
    let stored = manager.get_messages(&id).unwrap();
    assert_eq!(stored.len(), 15);
    let echo_messages = &stored[12..];
    assert!(echo_messages.iter().all(|message| message.skip_context));
    assert_eq!(echo_messages[0].content, transcript.system);
    assert_eq!(echo_messages[1].content, transcript.user);
    assert_eq!(echo_messages[2].content, transcript.assistant);

    // 下一次请求的消息：折叠视图 + PromptBuilder 过滤后不得包含回显内容。
    let folded = fold_history(&ctx.history, ctx.checkpoint.as_ref());
    let request = PromptBuilder::build(
        "system",
        "",
        &folded.messages,
        Path::new("/tmp"),
        "2026-12-12",
        AgentKind::Primary,
        None,
        0,
        &*trimmer,
    );
    assert!(
        request.iter().all(|message| !message.skip_context),
        "请求视图不得包含 skip_context 消息"
    );
    assert!(
        !request
            .iter()
            .any(|message| message.content.contains(&transcript.user)),
        "摘要请求的 user 输入不得进入下一次请求"
    );
    assert!(
        !request
            .iter()
            .any(|message| message.content.contains(&transcript.system)),
        "摘要请求的 system prompt 不得进入下一次请求"
    );
    assert_eq!(
        request.len(),
        folded.messages.len() + 1,
        "请求 = system + 折叠视图（无额外回显消息）"
    );

    manager.finish_loop(&id, SessionStatus::Idle).unwrap();
    drop(manager);

    // 恢复路径能看到三条回显消息。
    let reopened = fixture.reopen();
    let restored = reopened.get_messages(&id).unwrap();
    assert_eq!(restored.len(), 15);
    assert!(restored[12..].iter().all(|message| message.skip_context));
}

/// 验收 7：压缩失败后进入冷却，冷却期内跳过且不重复调用 provider。
#[tokio::test]
async fn end_to_end_failure_enters_cooldown() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(6);
    let provider = ScriptedProvider::failing();
    let guard = CompactionGuard::new();
    let trimmer = trimmer();
    let template = SummaryTemplate::builtin();

    let mut ctx = manager.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut ctx);
    let first =
        maybe_compact_at_turn_start(&mut ctx, &provider, &manager, &template, Some(0), &guard)
            .await;
    assert!(
        matches!(first, TriggerOutcome::Failed(_)),
        "expected Failed, got {first:?}"
    );
    assert_eq!(provider.calls(), 1);
    assert_eq!(ctx.history.len(), 12, "失败不得改动 history");
    assert!(ctx.checkpoint.is_none(), "失败不得设置 checkpoint");
    assert!(manager.latest_checkpoint(&id).unwrap().is_none());

    manager.finish_loop(&id, SessionStatus::Idle).unwrap();

    // 下一回合仍在冷却窗口内。
    let mut next = manager.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut next);
    let second =
        maybe_compact_at_turn_start(&mut next, &provider, &manager, &template, Some(0), &guard)
            .await;
    assert_eq!(second, TriggerOutcome::Cooldown);
    assert_eq!(provider.calls(), 1, "冷却期内不得再次调用 provider");
    assert!(next.checkpoint.is_none());
}

/// 压缩输入应携带被折叠区间的原文（保证摘要输入真实来自 history）。
#[tokio::test]
async fn end_to_end_summary_prompt_contains_prefix_history() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(6);
    let provider = ScriptedProvider::summary("s");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();

    let mut ctx = manager.start_loop(&id, &trimmer, None, None).unwrap();
    start(&mut ctx);
    let _ = maybe_compact_at_turn_start(
        &mut ctx,
        &provider,
        &manager,
        &SummaryTemplate::builtin(),
        Some(0),
        &guard,
    )
    .await;

    let prompt = provider.last_prompt();
    assert!(prompt.contains(&"u".repeat(40)), "摘要输入须含原始用户消息");
    assert!(
        !prompt.contains(SUMMARY_PREFIX),
        "摘要输入不能包含旧摘要伪消息"
    );
}

/// `SessionManager` 作为 `CheckpointStore` 的直连读写闭环。
#[tokio::test]
async fn session_manager_round_trips_checkpoints() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(1);
    let checkpoint = CompactionCheckpoint {
        session_id: id.clone(),
        up_to_index: 2,
        summary: "s".into(),
        prev_checkpoint_id: None,
        boundary_fingerprint: "deadbeefdeadbeef".into(),
        input_tokens: 11,
        output_tokens: 7,
        provider: "p".into(),
        model: "m".into(),
        template_version: "v1".into(),
        created_at: 1_000,
        updated_at: 1_000,
    };

    let result: Result<(), SessionError> = checkpoint_store_insert(&manager, &checkpoint);
    result.unwrap();

    let loaded = manager.latest_checkpoint(&id).unwrap().expect("checkpoint");
    assert_eq!(loaded.up_to_index, 2);
    assert_eq!(loaded.boundary_fingerprint, "deadbeefdeadbeef");
    assert_eq!(loaded.input_tokens, 11);
}

fn checkpoint_store_insert(
    store: &dyn CheckpointStore,
    checkpoint: &CompactionCheckpoint,
) -> Result<(), SessionError> {
    store.insert_checkpoint(checkpoint)
}

/// 验收项 1 + 2：200 条消息越过触发线 → 压缩成功，折叠视图占用量级下降。
///
/// 估算口径：每 turn = 2 条 40 字节消息，单条 `estimate_message_tokens`
/// = ceil(40/4) + 1 = 11；200 条 ≈ 2200 token。
#[tokio::test]
async fn end_to_end_two_hundred_messages_trigger_and_shrink() {
    let fixture = Fixture::new();
    let config = LlmConfig {
        model: "session-model".into(),
        provider: Some("session-provider".into()),
        max_context_tokens: 3000,
        max_output_tokens: 500,
        ..Default::default()
    };
    // 100 turn → 200 条消息。
    let (manager, id) = fixture.seed_with(100, config);
    let provider = ScriptedProvider::summary("compacted summary");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();

    let mut ctx = manager
        .start_loop(&id, &trimmer, None, None)
        .expect("start_loop");
    start(&mut ctx);
    assert_eq!(ctx.history.len(), 200, "100 turn = 200 条消息");

    // 压缩前：available = 3000 - 500 - 100(system) = 2400；触发线 = 1200。
    let before = measure_trigger(&ctx, 100);
    assert!(before.over_trigger, "2200 token 应越过 1200 触发线");
    assert_eq!(before.available, 2400);
    assert_eq!(before.occupied, 2200, "200 条 × 11 token");
    assert!(
        before.occupied > (before.available as f64 * 0.5) as u64,
        "占用须超过 trigger_ratio=0.5 的触发线"
    );

    let outcome = maybe_compact_at_turn_start(
        &mut ctx,
        &provider,
        &manager,
        &SummaryTemplate::builtin(),
        Some(100),
        &guard,
    )
    .await;
    let checkpoint = match outcome {
        TriggerOutcome::Compacted { checkpoint, .. } => checkpoint,
        other => panic!("expected Compacted, got {other:?}"),
    };
    assert_eq!(provider.calls(), 1, "首次触发调用一次摘要模型");

    // 发送视图 = 摘要伪消息 + 尾部原文。
    //
    // 本 harness 不跑真实首请求，`fold_history` 的结果就是该请求的 history。
    // 切割点由 `select_cut_point` 决定：target = max_context × target_ratio
    // = 3000 × 0.3 = 900；它取「最早使尾部 ≤ 900」的回合边界，
    // 即 200 - cut 条 × 11 ≤ 900 → cut = 120，尾部 80 条。
    // 故折叠视图 = 1 条摘要 + 80 条尾部原文 = 81 条（计划的 5 条仅在 target
    // 收紧到 ≈44~65 token 时出现，本窗口下不成立）。
    let folded = fold_history(&ctx.history, ctx.checkpoint.as_ref());
    let first = folded.messages.first().expect("folded view non-empty");
    assert!(
        first.content.starts_with(SUMMARY_PREFIX),
        "首条应为摘要伪消息：{}",
        first.content
    );
    assert_eq!(checkpoint.up_to_index, 120);
    assert_eq!(folded.messages.len(), 1 + (200 - checkpoint.up_to_index));
    assert!(folded.messages.len() == 81);
    assert!(
        folded.messages.len() * 2 < ctx.history.len(),
        "折叠视图须远小于 200 条全量：{}",
        folded.messages.len()
    );

    // 压缩后：available 不变，占用 ≈ 尾部 880 + 摘要伪消息 16 = 896。
    // 注意：实现里 target 线按 `max_context × target_ratio`（900）判定，
    // 而不是 `available × 0.3`（720），故这里以 900 为基准断言。
    let after = measure_trigger(&ctx, 100);
    assert_eq!(after.available, before.available);
    assert!(!after.over_trigger, "折叠后应低于触发线");
    assert_eq!(after.occupied, 896);
    assert!(
        after.occupied <= 900 + 64,
        "占用应贴近 target 线（900）加上摘要开销：{}",
        after.occupied
    );
    assert!(
        after.occupied * 2 < before.occupied,
        "量级下降：{} → {}",
        before.occupied,
        after.occupied
    );

    assert_eq!(ctx.history.len(), 200, "压缩不裁剪内存 history");
    let persisted = manager.latest_checkpoint(&id).unwrap().expect("checkpoint");
    assert_eq!(persisted.summary, "compacted summary");
}

/// 验收项 7：切换模型窗口后 checkpoint 保留、预算按新窗口重算；切回小窗口
/// 后可再次压缩，且新摘要基于前序摘要增量更新（链式）。
#[tokio::test]
async fn end_to_end_model_switch_recomputes_budget_keeps_checkpoint() {
    let fixture = Fixture::new();
    let (manager, id) = fixture.seed(6);
    let provider = ScriptedProvider::summary("compacted summary");
    let guard = CompactionGuard::new();
    let trimmer = trimmer();
    let template = SummaryTemplate::builtin();
    // 局部策略：keep_recent_turns=1，保证切回小窗口、history 增长后仍有切割点。
    let small_policy = CompactionPolicy {
        keep_recent_turns: 1,
        ..policy()
    };

    // 第一回合（小窗口 200/50）：触发一次压缩。
    let mut ctx = manager
        .start_loop(&id, &trimmer, None, None)
        .expect("start_loop");
    ctx.compaction = small_policy.clone();
    let small_available = measure_trigger(&ctx, 0).available;
    assert_eq!(small_available, 150, "200 - 50 = 150");

    let first =
        maybe_compact_at_turn_start(&mut ctx, &provider, &manager, &template, Some(0), &guard)
            .await;
    let first_up_to = match first {
        TriggerOutcome::Compacted { checkpoint, .. } => checkpoint.up_to_index,
        other => panic!("expected Compacted, got {other:?}"),
    };
    assert!(first_up_to > 0 && first_up_to < 12);
    assert_eq!(provider.calls(), 1);
    assert_eq!(ctx.history.len(), 12);

    manager.finish_loop(&id, SessionStatus::Idle).unwrap();
    drop(manager);

    // 切到更大窗口的模型：8000/500。
    let reopened = fixture.reopen();
    reopened
        .update_config(
            &id,
            LlmConfig {
                model: "big-model".into(),
                provider: Some("session-provider".into()),
                max_context_tokens: 8000,
                max_output_tokens: 500,
                ..Default::default()
            },
        )
        .unwrap();
    let mut ctx = reopened
        .start_loop(&id, &trimmer, None, None)
        .expect("start_loop big window");
    ctx.compaction = small_policy.clone();

    // checkpoint 保留（`start_loop` 从 SQLite 恢复，边界指纹校验通过）。
    let restored = ctx.checkpoint.clone().expect("checkpoint restored");
    assert_eq!(restored.up_to_index, first_up_to);
    assert_eq!(restored.summary, "compacted summary");
    assert_eq!(ctx.history.len(), 12, "恢复后 history 仍是全量");

    // 预算按新窗口重算：available = 8000 - 500 = 7500。
    let big_available = measure_trigger(&ctx, 0).available;
    assert_eq!(big_available, 7500);
    assert!(
        big_available > small_available,
        "大窗口 available 应明显变大：{small_available} → {big_available}"
    );
    let big_outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &reopened, &template, Some(0), &guard)
            .await;
    assert_eq!(
        big_outcome,
        TriggerOutcome::BelowTrigger,
        "大窗口下同一占用不再越线"
    );
    assert_eq!(provider.calls(), 1, "未越线不得再次调用 provider");

    // 切回小窗口，并模拟后续回合继续累积 3 turn（+6 条消息）。
    //
    // 说明：只切回窗口而不追加消息时，上次压缩后占用（≈ target 线）仍低于
    // 触发线，`maybe_compact_at_turn_start` 会返回 `BelowTrigger`；追加消息
    // 才能让「再次压缩」真实发生，从而验证链式摘要。
    reopened.update_config(&id, session_config()).unwrap();
    reopened.finish_loop(&id, SessionStatus::Idle).unwrap();
    for message in turn_messages(3) {
        reopened.append_message(&id, message).unwrap();
    }

    let mut ctx = reopened
        .start_loop(&id, &trimmer, None, None)
        .expect("start_loop small window again");
    ctx.compaction = small_policy.clone();
    let restored = ctx.checkpoint.clone().expect("checkpoint still restored");
    assert_eq!(restored.up_to_index, first_up_to, "切回窗口不丢 checkpoint");
    assert_eq!(ctx.history.len(), 18, "12 条原始 + 6 条新增");

    let before = measure_trigger(&ctx, 0);
    assert!(before.over_trigger, "新增消息后应重新越过触发线");

    let second =
        maybe_compact_at_turn_start(&mut ctx, &provider, &reopened, &template, Some(0), &guard)
            .await;
    let second_up_to = match second {
        TriggerOutcome::Compacted { checkpoint, .. } => checkpoint.up_to_index,
        other => panic!("expected Compacted, got {other:?}"),
    };
    assert!(
        second_up_to >= first_up_to,
        "新切割点不得回退：{first_up_to} → {second_up_to}"
    );
    assert_eq!(provider.calls(), 2, "第二次压缩调用第二个摘要请求");
    // 链式证据：第二次摘要输入包含第一次的摘要正文。
    // （实现以「上一份摘要 + 本段对话」渲染，使用 `{prev_summary}`/
    // `{messages}` 占位，不含 `SUMMARY_PREFIX` 前缀。）
    assert!(
        provider.last_prompt().contains("compacted summary"),
        "第二份摘要请求应带上前序摘要正文"
    );
}
