//! `compaction_trigger` 测试（计划步骤 6b 的 7 条用例）。
//!
//! 说明：触发逻辑以 `&mut AgentLoopContext` 为输入，可直接在「回合起点、
//! 首次 LLM 调用之前」调用；本文件只验证触发/互斥/注入语义，不启动真实 loop。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::{Stream, stream};
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplate};
use visp_core::agent::{AgentKind, AgentLoopContext};
use visp_core::compaction::{
    CheckpointStore, CompactionCheckpoint, CompactionPolicy, SUMMARY_PREFIX, fold_history,
};
use visp_core::context::NoopTrimmer;
use visp_core::error::{LlmError, SessionError};
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};
use visp_db::{PromptSnapshotRecord, SqliteSessionStore};

use super::*;
use crate::compactor::CompactionGuard;

// ── 测试替身 ──────────────────────────────────────────────────────────────

#[derive(Default)]
struct MemoryStore {
    checkpoints: Mutex<Vec<CompactionCheckpoint>>,
}

impl CheckpointStore for MemoryStore {
    fn latest_checkpoint(
        &self,
        session_id: &str,
    ) -> Result<Option<CompactionCheckpoint>, SessionError> {
        Ok(self
            .checkpoints
            .lock()
            .unwrap()
            .iter()
            .filter(|checkpoint| checkpoint.session_id == session_id)
            .max_by_key(|checkpoint| checkpoint.up_to_index)
            .cloned())
    }

    fn insert_checkpoint(&self, checkpoint: &CompactionCheckpoint) -> Result<(), SessionError> {
        let mut checkpoints = self.checkpoints.lock().unwrap();
        if let Some(existing) = checkpoints.iter_mut().find(|candidate| {
            candidate.session_id == checkpoint.session_id
                && candidate.up_to_index == checkpoint.up_to_index
        }) {
            *existing = checkpoint.clone();
        } else {
            checkpoints.push(checkpoint.clone());
        }
        Ok(())
    }

    fn list_checkpoints(
        &self,
        session_id: &str,
    ) -> Result<Vec<CompactionCheckpoint>, SessionError> {
        Ok(self
            .checkpoints
            .lock()
            .unwrap()
            .iter()
            .filter(|checkpoint| checkpoint.session_id == session_id)
            .cloned()
            .collect())
    }
}

enum Script {
    Events(Vec<ChatEvent>),
    Error(LlmError),
}

struct RecordingProvider {
    scripts: Mutex<VecDeque<Script>>,
    prompts: Mutex<Vec<String>>,
}

impl RecordingProvider {
    fn new(scripts: Vec<Script>) -> Self {
        Self {
            scripts: Mutex::new(scripts.into()),
            prompts: Mutex::new(Vec::new()),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    fn calls(&self) -> usize {
        self.prompts.lock().unwrap().len()
    }
}

#[async_trait]
impl LlmProvider for RecordingProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        _tools: &[ToolDefinition],
        _config: &LlmConfig,
        _cancel: &CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        let prompt = messages
            .iter()
            .map(|message| message.content.clone())
            .collect::<Vec<_>>()
            .join("\n");
        self.prompts.lock().unwrap().push(prompt);

        let script = self
            .scripts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Script::Events(vec![ChatEvent::Done]));
        match script {
            Script::Events(events) => Ok(Box::pin(stream::iter(events.into_iter().map(Ok)))),
            Script::Error(error) => Err(error),
        }
    }
}

fn summary_script(text: &str) -> Script {
    Script::Events(vec![
        ChatEvent::TextDelta(text.to_string()),
        ChatEvent::Done,
    ])
}

fn turn_history(turns: usize) -> Vec<Message> {
    let mut history = Vec::new();
    for _ in 0..turns {
        history.push(Message::user("u".repeat(40)));
        history.push(Message::assistant("a".repeat(40)));
    }
    history
}

fn config() -> LlmConfig {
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
        min_messages: 0,
        max_summary_tokens: 200,
        timeout_secs: 1,
        failure_cooldown_turns: 3,
        max_consecutive_compactions: 3,
        summary_provider: None,
        summary_model: None,
        summary_max_context_tokens: 0,
        in_turn: Default::default(),
    }
}

fn test_ctx(
    history: Vec<Message>,
    config: LlmConfig,
    policy: CompactionPolicy,
) -> AgentLoopContext {
    AgentLoopContext {
        session_id: "sess-trigger".into(),
        history,
        working_dir: PathBuf::from("/tmp"),
        config,
        cancel_token: CancellationToken::new(),
        context_trimmer: Arc::new(NoopTrimmer),
        global_tx: None,
        permission_rules: None,
        bash_confirm_mode: true,
        agent_kind: AgentKind::Primary,
        depth: 0,
        parent_session_id: "sess-trigger".into(),
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        next_message_seq: 1,
        checkpoint: None,
        system_tokens_override: None,
        compaction: policy,
        event_publisher: None,
        turn_start_index: 0,
        turn_fold_state: Default::default(),
        in_turn_compactor: None,
        in_turn_echo: None,
    }
}

fn template() -> SummaryTemplate {
    SummaryTemplate::builtin()
}

// ── 7 条用例 ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn below_trigger_skips() {
    let mut ctx = test_ctx(turn_history(1), config(), policy());
    let provider = RecordingProvider::new(vec![]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    let outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;

    assert_eq!(outcome, TriggerOutcome::BelowTrigger);
    assert_eq!(provider.calls(), 0, "below trigger must not call provider");
    assert!(ctx.checkpoint.is_none());
    assert!(store.list_checkpoints("sess-trigger").unwrap().is_empty());
}

#[tokio::test]
async fn min_messages_gate_skips_short_history() {
    let mut ctx = test_ctx(turn_history(6), config(), policy());
    // token 口径已越线，但 12 条消息 < 20 → 会话太短，不压缩。
    let mut gate = policy();
    gate.min_messages = 20;
    ctx.compaction = gate;

    let provider = RecordingProvider::new(vec![]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    let outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;

    assert_eq!(outcome, TriggerOutcome::TooFewMessages);
    assert_eq!(
        provider.calls(),
        0,
        "min_messages gate must not call provider"
    );
    assert!(ctx.checkpoint.is_none());
    assert!(store.list_checkpoints("sess-trigger").unwrap().is_empty());

    // 门槛不进入冷却/计数：调低门槛后同一会话立即可以压缩。
    ctx.compaction.min_messages = 0;
    let provider = RecordingProvider::new(vec![summary_script("short history compacted")]);
    let outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    assert!(
        matches!(outcome, TriggerOutcome::Compacted { .. }),
        "gate must not leave cooldown behind, got {outcome:?}"
    );
}

#[tokio::test]
async fn over_trigger_compacts_before_first_call() {
    let mut ctx = test_ctx(turn_history(6), config(), policy());
    // 旧账本应在压缩成功后清空。
    ctx.anchor_prompt_tokens = Some(9_999);
    ctx.pending_append_tokens = 7;
    let provider = RecordingProvider::new(vec![summary_script("compacted summary")]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    let outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;

    match outcome {
        TriggerOutcome::Compacted {
            checkpoint,
            covered,
        } => {
            assert_eq!(checkpoint.summary, "compacted summary");
            assert!(covered > 0);
        }
        other => panic!("expected Compacted, got {other:?}"),
    }
    assert_eq!(provider.calls(), 1);
    assert!(ctx.anchor_prompt_tokens.is_none());
    assert_eq!(ctx.pending_append_tokens, 0);
    assert!(ctx.checkpoint.is_some());

    // 首个 LLM 请求应使用折叠视图：首条为摘要伪消息。
    let folded = fold_history(&ctx.history, ctx.checkpoint.as_ref());
    let first = folded.messages.first().expect("folded view is non-empty");
    assert!(
        first.content.starts_with(SUMMARY_PREFIX),
        "first message must be the folded summary, got: {}",
        first.content
    );
}

#[tokio::test]
async fn compacting_mutex_blocks_reentry() {
    let mut ctx = test_ctx(turn_history(6), config(), policy());
    let provider = RecordingProvider::new(vec![summary_script("should not happen")]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    // 模拟「压缩执行期」：互斥已被占用。
    let held = guard.try_lock("sess-trigger").expect("lock is free");

    let outcome =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;

    assert_eq!(outcome, TriggerOutcome::Busy);
    assert_eq!(provider.calls(), 0, "re-entry must not call summary model");
    assert!(ctx.checkpoint.is_none());

    drop(held);
    assert!(guard.try_lock("sess-trigger").is_some(), "lock released");
}

#[tokio::test]
async fn flag_cleared_on_failure() {
    let mut ctx = test_ctx(turn_history(6), config(), policy());
    let mut policy = policy();
    policy.failure_cooldown_turns = 2;
    ctx.compaction = policy;
    let provider = RecordingProvider::new(vec![
        Script::Error(LlmError::Stream("boom".into())),
        summary_script("retry succeeded"),
    ]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    let failed =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    assert!(matches!(failed, TriggerOutcome::Failed(_)));
    assert_eq!(guard.consecutive_failures("sess-trigger"), 1);

    // 互斥已释放（失败不持有锁）。
    assert!(guard.try_lock("sess-trigger").is_some());
    assert!(ctx.checkpoint.is_none());

    // 冷却窗口内：直接跳过，不再调用 provider。
    let cooldown =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    assert_eq!(cooldown, TriggerOutcome::Cooldown);
    assert_eq!(provider.calls(), 1);

    // 超出冷却后可重试并成功。
    let retried =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    assert!(matches!(retried, TriggerOutcome::Compacted { .. }));
    assert_eq!(provider.calls(), 2);
}

#[test]
fn logging_fields_present() {
    let ctx = test_ctx(turn_history(6), config(), policy());
    let measurement = measure_trigger(&ctx, 0);

    assert_eq!(measurement.session_id, "sess-trigger");
    assert_eq!(measurement.available, 150, "available = 200 - 50 - 0");
    assert!(measurement.occupied > 0);
    assert!(measurement.over_trigger);
    assert!(
        measurement.ratio > 0.5,
        "ratio should exceed trigger_ratio, got {}",
        measurement.ratio
    );

    let below = measure_trigger(&test_ctx(turn_history(1), config(), policy()), 0);
    assert!(!below.over_trigger);
    assert_eq!(below.session_id, "sess-trigger");
}

#[tokio::test]
async fn system_tokens_override_from_snapshot() {
    let snapshot_store = SqliteSessionStore::open_in_memory().unwrap();
    snapshot_store
        .upsert_prompt_snapshot(&PromptSnapshotRecord::new(
            "provider-x",
            "model-x",
            "/tmp",
            "system prompt",
            "hash",
            Some(1234),
        ))
        .unwrap();

    let llm = LlmConfig {
        model: "model-x".into(),
        provider: Some("provider-x".into()),
        max_context_tokens: 100_000,
        max_output_tokens: 1_000,
        ..Default::default()
    };
    let resolved =
        crate::prompt_snapshot::snapshot_estimated_tokens(&snapshot_store, &llm, Path::new("/tmp"));
    assert_eq!(resolved, Some(1234));

    let mut ctx = test_ctx(turn_history(1), llm, policy());
    let provider = RecordingProvider::new(vec![]);
    let outcome = maybe_compact_at_turn_start(
        &mut ctx,
        &provider,
        &snapshot_store,
        &template(),
        resolved,
        &CompactionGuard::new(),
    )
    .await;

    assert_eq!(outcome, TriggerOutcome::BelowTrigger);
    assert_eq!(
        ctx.system_tokens_override,
        Some(1234),
        "snapshot value must be injected even when no compaction happens"
    );
}

#[tokio::test]
async fn chained_compaction_includes_prev() {
    let mut ctx = test_ctx(turn_history(6), config(), policy());
    let provider = RecordingProvider::new(vec![
        summary_script("FIRST-SUMMARY"),
        summary_script("SECOND-SUMMARY"),
    ]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();

    let first =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    let TriggerOutcome::Compacted { .. } = first else {
        panic!("first compaction failed: {first:?}");
    };

    // 继续推进历史，使第二次触发时仍越过阈值。
    ctx.history.extend(turn_history(6));

    let second =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template(), Some(0), &guard)
            .await;
    let TriggerOutcome::Compacted { checkpoint, .. } = second else {
        panic!("second compaction failed: {second:?}");
    };

    assert_eq!(checkpoint.summary, "SECOND-SUMMARY");
    assert_eq!(provider.calls(), 2);
    let prompts = provider.prompts();
    assert!(
        prompts[1].contains("FIRST-SUMMARY"),
        "second summary input must include the previous summary"
    );
}

/// 连续自动压缩达上限后，即使压缩完仍越触发线，下一回合起点也进入冷却，
/// 不会每回合重复调用摘要模型。
#[tokio::test]
async fn consecutive_cap_prevents_repeated_compaction() {
    // 每条消息 200 字符（51 token）：压缩到 keep_recent_turns 下限后
    // 折叠视图（摘要 + 2 条原文 ≈ 114 token）仍高于触发线（available=150 → 75）。
    let mut history = Vec::new();
    for _ in 0..6 {
        history.push(Message::user("u".repeat(200)));
        history.push(Message::assistant("a".repeat(200)));
    }
    let capped_policy = CompactionPolicy {
        max_consecutive_compactions: 1,
        ..policy()
    };
    let mut ctx = test_ctx(history, config(), capped_policy);
    let provider = RecordingProvider::new(vec![summary_script("compacted summary")]);
    let store = MemoryStore::default();
    let guard = CompactionGuard::new();
    let template = template();

    let first =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template, Some(0), &guard).await;
    assert!(
        matches!(first, TriggerOutcome::Compacted { .. }),
        "expected Compacted, got {first:?}"
    );
    assert!(
        measure_trigger(&ctx, 0).over_trigger,
        "压缩后仍应高于触发线（用例前提）"
    );

    let second =
        maybe_compact_at_turn_start(&mut ctx, &provider, &store, &template, Some(0), &guard).await;
    assert_eq!(second, TriggerOutcome::Cooldown);
    assert_eq!(provider.calls(), 1, "冷却期内不得再次调用摘要模型");
}

/// 异常配置防御：`max_output_tokens >= max_context_tokens` 时，available 退化为
/// `max_context − system`（不扣输出预留），触发线不再归零，避免每回合必压。
#[test]
fn degenerate_output_reserve_uses_window_basis() {
    // 复刻真实事故配置：窗口 100K，输出预留 131072（> 窗口）。
    // 对应测试配置：窗口 200，输出预留 250。
    let measurement = measure_trigger(&test_ctx(turn_history(1), degenerate_config(), policy()), 0);
    assert_eq!(
        measurement.available, 200,
        "available = max_context（输出预留 >= 窗口时不扣）"
    );
    // 触发线 = 200 × 0.5 = 100；2 条消息 ≈ 22 token，不应触发。
    assert!(
        !measurement.over_trigger,
        "短历史不应触发（触发线不再为 0）"
    );

    // 长历史（12 条 × 11 = 132 > 100）正常越线。
    assert!(
        measure_trigger(&test_ctx(turn_history(6), degenerate_config(), policy()), 0).over_trigger
    );

    // system 真值照常扣除。
    let with_system = measure_trigger(
        &test_ctx(turn_history(1), degenerate_config(), policy()),
        150,
    );
    assert_eq!(with_system.available, 50, "available = 200 − 150（system）");
}

fn degenerate_config() -> LlmConfig {
    LlmConfig {
        model: "session-model".into(),
        provider: Some("session-provider".into()),
        max_context_tokens: 200,
        max_output_tokens: 250,
        ..Default::default()
    }
}
