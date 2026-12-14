//! `compactor` 测试（计划步骤 6a 的 10 条用例）。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream};
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplate};
use visp_context::compaction::{CutPolicy, fold_history, select_cut_point};
use visp_core::compaction::{CheckpointStore, CompactionCheckpoint, CompactionPolicy};
use visp_core::error::{LlmError, SessionError};
use visp_core::message::{Message, ToolDefinition, estimate_message_tokens};
use visp_core::provider::{ChatEvent, LlmProvider};

use super::*;

// ── 测试替身 ──────────────────────────────────────────────────────────────

#[derive(Default)]
struct MemoryStore {
    checkpoints: Mutex<Vec<CompactionCheckpoint>>,
    fail_insert: AtomicBool,
}

impl MemoryStore {
    fn failing() -> Self {
        Self {
            checkpoints: Mutex::new(Vec::new()),
            fail_insert: AtomicBool::new(true),
        }
    }

    fn all(&self) -> Vec<CompactionCheckpoint> {
        self.checkpoints.lock().unwrap().clone()
    }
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
        if self.fail_insert.load(Ordering::SeqCst) {
            return Err(SessionError::Other("insert failed".into()));
        }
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
        let mut list: Vec<_> = self
            .all()
            .into_iter()
            .filter(|checkpoint| checkpoint.session_id == session_id)
            .collect();
        list.sort_by_key(|checkpoint| checkpoint.up_to_index);
        Ok(list)
    }
}

enum Script {
    Events(Vec<ChatEvent>),
    Hang,
    /// 每个事件前先睡 `interval`，共 `chunks` 个 TextDelta 后接 `Done`：
    /// 总时长 `(chunks + 1) * interval`，用于验证空闲超时语义。
    Drip {
        interval: Duration,
        chunks: usize,
    },
    /// 先产出 `prefix` 个 TextDelta，然后永久停顿（流不结束也不出事件）。
    StallAfterPrefix {
        prefix: usize,
    },
}

#[derive(Clone)]
struct RecordedRequest {
    tools: Vec<ToolDefinition>,
    temperature: f64,
    model: String,
    provider: Option<String>,
}

struct ScriptProvider {
    scripts: Mutex<VecDeque<Script>>,
    requests: Mutex<Vec<RecordedRequest>>,
}

impl ScriptProvider {
    fn new(scripts: Vec<Script>) -> Self {
        Self {
            scripts: Mutex::new(scripts.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl LlmProvider for ScriptProvider {
    async fn chat_stream(
        &self,
        _messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        _cancel: &CancellationToken,
    ) -> Result<
        std::pin::Pin<Box<dyn futures::Stream<Item = Result<ChatEvent, LlmError>> + Send>>,
        LlmError,
    > {
        self.requests.lock().unwrap().push(RecordedRequest {
            tools: tools.to_vec(),
            temperature: config.temperature,
            model: config.model.clone(),
            provider: config.provider.clone(),
        });

        let script = self
            .scripts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Script::Events(vec![ChatEvent::Done]));
        match script {
            Script::Events(events) => Ok(Box::pin(stream::iter(events.into_iter().map(Ok)))),
            Script::Hang => Ok(Box::pin(stream::pending())),
            Script::Drip { interval, chunks } => {
                let mut events: Vec<Result<ChatEvent, LlmError>> = (0..chunks)
                    .map(|_| Ok(ChatEvent::TextDelta("a".into())))
                    .collect();
                events.push(Ok(ChatEvent::Done));
                // 每个事件前先睡 `interval`：相邻事件间隔 = interval。
                Ok(Box::pin(stream::iter(events).then(
                    move |event| async move {
                        tokio::time::sleep(interval).await;
                        event
                    },
                )))
            }
            Script::StallAfterPrefix { prefix } => {
                let events: Vec<Result<ChatEvent, LlmError>> = (0..prefix)
                    .map(|_| Ok(ChatEvent::TextDelta("a".into())))
                    .collect();
                Ok(Box::pin(stream::iter(events).chain(stream::pending())))
            }
        }
    }
}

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

/// 6 个完整回合（user/assistant 各 40 字符），足以产生切割点。
fn turn_history() -> Vec<Message> {
    turns(6)
}

/// N 个完整回合（user/assistant 各 40 字符 → 每条 11 token）。
fn turns(count: usize) -> Vec<Message> {
    let mut history = Vec::new();
    for _ in 0..count {
        history.push(Message::user("u".repeat(40)));
        history.push(Message::assistant("a".repeat(40)));
    }
    history
}

fn summary_events(text: &str) -> Script {
    summary_events_with_output_tokens(text, 5)
}

/// 指定 provider 上报的 `output_tokens`（0 表示 provider 未给 usage）。
fn summary_events_with_output_tokens(text: &str, output_tokens: u32) -> Script {
    Script::Events(vec![
        ChatEvent::TextDelta(text.to_string()),
        ChatEvent::UsageInfo {
            input_tokens: 10,
            output_tokens,
            tool_calls: 0,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            cost: None,
            cache_creation_5m_input_tokens: None,
            cache_creation_1h_input_tokens: None,
        },
        ChatEvent::Done,
    ])
}

fn template() -> SummaryTemplate {
    SummaryTemplate::builtin()
}

async fn run(
    history: &[Message],
    config: &LlmConfig,
    policy: &CompactionPolicy,
    provider: &dyn LlmProvider,
    store: &dyn CheckpointStore,
    cancel: &CancellationToken,
) -> Result<Option<CompactionCheckpoint>, CompactionError> {
    run_compaction(
        CompactionJob {
            session_id: "sess-1",
            history,
            session_config: config,
            system_tokens: 1000,
            policy,
            template: &template(),
            language: SUMMARY_LANGUAGE,
            cancel,
            force: false,
        },
        provider,
        store,
    )
    .await
}

// ── 10 条用例 ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn success_writes_checkpoint() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("durable summary")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let checkpoint = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect("compaction succeeds")
    .expect("cut point exists");

    assert_eq!(checkpoint.session_id, "sess-1");
    assert_eq!(checkpoint.summary, "durable summary");
    assert!(checkpoint.up_to_index > 0 && checkpoint.up_to_index < history.len());
    assert!(!checkpoint.boundary_fingerprint.is_empty());
    assert_eq!(checkpoint.template_version, template().version_tag());
    assert_eq!(checkpoint.input_tokens, 10);
    assert_eq!(checkpoint.output_tokens, 5);

    let stored = store.latest_checkpoint("sess-1").unwrap().unwrap();
    assert_eq!(stored, checkpoint);
}

// ── 回显（sink）──────────────────────────────────────────────────────────

#[derive(Default)]
struct RecordingEcho {
    calls: Mutex<Vec<(&'static str, String)>>,
    transcript: Mutex<EchoTranscript>,
}

#[async_trait]
impl CompactionEcho for RecordingEcho {
    async fn system(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().system = text.to_string();
        self.calls
            .lock()
            .unwrap()
            .push(("system", text.to_string()));
        Ok(())
    }

    async fn user(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().user = text.to_string();
        self.calls.lock().unwrap().push(("user", text.to_string()));
        Ok(())
    }

    async fn assistant_delta(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().assistant.push_str(text);
        self.calls
            .lock()
            .unwrap()
            .push(("assistant", text.to_string()));
        Ok(())
    }

    fn transcript(&self) -> EchoTranscript {
        self.transcript.lock().unwrap().clone()
    }
}

/// 回显发送永远失败（模拟 sink 已关闭）。
struct FailingEcho;

#[async_trait]
impl CompactionEcho for FailingEcho {
    async fn system(&self, _: &str) -> Result<(), String> {
        Err("closed".into())
    }
    async fn user(&self, _: &str) -> Result<(), String> {
        Err("closed".into())
    }
    async fn assistant_delta(&self, _: &str) -> Result<(), String> {
        Err("closed".into())
    }
    async fn finish_assistant(&self) -> Result<(), String> {
        Err("closed".into())
    }
    fn transcript(&self) -> EchoTranscript {
        EchoTranscript::default()
    }
}

async fn run_with_echo(
    history: &[Message],
    provider: &dyn LlmProvider,
    store: &dyn CheckpointStore,
    cancel: &CancellationToken,
    echo: &dyn CompactionEcho,
) -> Result<Option<CompactionCheckpoint>, CompactionError> {
    run_compaction_with_echo(
        CompactionJob {
            session_id: "sess-1",
            history,
            session_config: &session_config(),
            system_tokens: 1000,
            policy: &policy(),
            template: &template(),
            language: SUMMARY_LANGUAGE,
            cancel,
            force: false,
        },
        provider,
        store,
        Some(echo),
    )
    .await
}

/// 有 sink 时按「system → user → assistant 增量」顺序回显。
#[tokio::test]
async fn echo_receives_system_user_then_assistant_in_order() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("durable summary")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();
    let echo = RecordingEcho::default();

    let checkpoint = run_with_echo(&history, &provider, &store, &cancel, &echo)
        .await
        .expect("compaction succeeds")
        .expect("cut point exists");
    assert_eq!(checkpoint.summary, "durable summary");

    let calls = echo.calls.lock().unwrap();
    assert_eq!(
        calls.len(),
        3,
        "一段 system、一段 user、一段 assistant 增量"
    );
    assert_eq!(calls[0].0, "system");
    assert_eq!(calls[1].0, "user");
    assert_eq!(calls[2].0, "assistant");
    assert_eq!(calls[2].1, "durable summary");

    let transcript = echo.transcript();
    assert!(!transcript.system.is_empty());
    assert!(transcript.user.contains("u".repeat(40).as_str()));
    assert_eq!(transcript.assistant, "durable summary");
}

/// 回显失败（sink 已关闭）不影响压缩成功与 checkpoint 写入。
#[tokio::test]
async fn failing_echo_does_not_block_compaction() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("still durable")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let checkpoint = run_with_echo(&history, &provider, &store, &cancel, &FailingEcho)
        .await
        .expect("echo failure must not fail compaction")
        .expect("cut point exists");
    assert_eq!(checkpoint.summary, "still durable");
    assert_eq!(
        store.latest_checkpoint("sess-1").unwrap().unwrap(),
        checkpoint
    );
}

#[tokio::test]
async fn no_tools_sent() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("summary")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .unwrap()
    .unwrap();

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].tools.is_empty(),
        "summary call must send no tools"
    );
    assert_eq!(requests[0].temperature, 0.0);
}

#[tokio::test]
async fn timeout_aborts() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![Script::Hang]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let error = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect_err("hanging provider must time out");
    assert_eq!(error, CompactionError::TimedOut);
    assert!(store.all().is_empty(), "timeout must not write checkpoint");
}

/// 空闲超时语义：chunk 间隔小于超时窗口的慢流，即使总时长超过窗口也照常完成。
#[tokio::test(start_paused = true)]
async fn idle_timeout_allows_slow_drip() {
    let history = turn_history();
    // 10 个 chunk、间隔 200ms：总时长 2.2s 远超 1s 的总窗口，但间隔均 < 1s。
    let provider = ScriptProvider::new(vec![Script::Drip {
        interval: Duration::from_millis(200),
        chunks: 10,
    }]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let checkpoint = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect("slow-but-alive stream must not time out")
    .expect("cut point exists");
    assert_eq!(checkpoint.summary, "a".repeat(10));
}

/// 空闲超时语义：流中途停顿（出过 chunk 但不再有事件）同样判超时。
#[tokio::test(start_paused = true)]
async fn idle_timeout_fires_on_mid_stream_stall() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![Script::StallAfterPrefix { prefix: 1 }]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let error = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect_err("stalled stream must time out");
    assert_eq!(error, CompactionError::TimedOut);
    assert!(store.all().is_empty(), "timeout must not write checkpoint");
}

#[tokio::test]
async fn cancel_aborts() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![Script::Hang]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let cancel_for_task = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel_for_task.cancel();
    });

    let error = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect_err("cancel must abort compaction");
    assert_eq!(error, CompactionError::Cancelled);
    assert!(store.all().is_empty(), "cancel must not write checkpoint");
}

#[tokio::test]
async fn empty_summary_retries_once() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![
        Script::Events(vec![ChatEvent::Done]),
        summary_events("second attempt"),
    ]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let checkpoint = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .unwrap()
    .expect("cut point exists");

    assert_eq!(checkpoint.summary, "second attempt");
    assert_eq!(provider.calls(), 2, "empty summary must retry exactly once");
}

#[tokio::test]
async fn missing_usage_skips_length_check() {
    let history = turn_history();
    let long = "中".repeat(400);
    // output_tokens = 0 表示 provider 未上报 usage：不校验长度，直接接受。
    let provider = ScriptProvider::new(vec![summary_events_with_output_tokens(&long, 0)]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();
    let mut policy = policy();
    policy.max_summary_tokens = 10;

    let checkpoint = run(
        &history,
        &session_config(),
        &policy,
        &provider,
        &store,
        &cancel,
    )
    .await
    .unwrap()
    .expect("cut point exists");

    assert_eq!(checkpoint.summary, long);
    assert_eq!(checkpoint.output_tokens, 0);
    assert_eq!(provider.calls(), 1, "missing usage must not trigger retry");
}

#[tokio::test]
async fn too_long_summary_is_accepted_without_validation() {
    let history = turn_history();
    let too_long = "x".repeat(200);
    // 长度校验已移除：超长摘要直接接受，不做重试、不失败。
    let provider = ScriptProvider::new(vec![summary_events_with_output_tokens(&too_long, 11)]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();
    let mut policy = policy();
    policy.max_summary_tokens = 10;

    let checkpoint = run(
        &history,
        &session_config(),
        &policy,
        &provider,
        &store,
        &cancel,
    )
    .await
    .unwrap()
    .expect("cut point exists");

    assert_eq!(checkpoint.summary, too_long);
    assert_eq!(checkpoint.output_tokens, 11);
    assert_eq!(provider.calls(), 1, "over-length summary must not retry");
    assert!(
        !store.all().is_empty(),
        "accepted summary must write checkpoint"
    );
}

#[tokio::test]
async fn db_failure_keeps_memory_view() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("summary")]);
    let store = MemoryStore::failing();
    let cancel = CancellationToken::new();
    let history_before = history.clone();

    let error = run(
        &history,
        &session_config(),
        &policy(),
        &provider,
        &store,
        &cancel,
    )
    .await
    .expect_err("insert failure must surface");
    assert!(matches!(error, CompactionError::Store(_)));
    assert!(
        store.all().is_empty(),
        "failed insert must not persist a checkpoint"
    );
    assert_eq!(history, history_before, "real history must stay untouched");
}

#[test]
fn cooldown_suppresses_retry() {
    let guard = CompactionGuard::new();
    let first = guard.begin_turn("sess-1", 3);
    assert!(!first.cooldown_active, "first attempt is never in cooldown");
    guard.record_failure("sess-1", first.turn);
    assert_eq!(guard.consecutive_failures("sess-1"), 1);

    // 冷却窗口内（turn 2、3）直接跳过。
    assert!(guard.begin_turn("sess-1", 3).cooldown_active);
    assert!(guard.begin_turn("sess-1", 3).cooldown_active);
    // 到达窗口边界（turn 4）后允许重试。
    assert!(!guard.begin_turn("sess-1", 3).cooldown_active);

    // 成功清空冷却。
    guard.record_success("sess-1");
    assert_eq!(guard.consecutive_failures("sess-1"), 0);
    assert!(!guard.begin_turn("sess-1", 3).cooldown_active);
}

#[tokio::test]
async fn follows_session_model_by_default() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("summary")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();
    let config = session_config();

    let checkpoint = run(&history, &config, &policy(), &provider, &store, &cancel)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(checkpoint.provider, "session-provider");
    assert_eq!(checkpoint.model, "session-model");
    let requests = provider.requests();
    assert_eq!(requests[0].model, "session-model");
    assert_eq!(requests[0].provider.as_deref(), Some("session-provider"));
}

#[tokio::test]
async fn explicit_summary_model_overrides() {
    let history = turn_history();
    let provider = ScriptProvider::new(vec![summary_events("summary")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();
    let mut policy = policy();
    policy.summary_provider = Some("summary-provider".into());
    policy.summary_model = Some("summary-model".into());

    let checkpoint = run(
        &history,
        &session_config(),
        &policy,
        &provider,
        &store,
        &cancel,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(checkpoint.provider, "summary-provider");
    assert_eq!(checkpoint.model, "summary-model");
    let requests = provider.requests();
    assert_eq!(requests[0].model, "summary-model");
    assert_eq!(requests[0].provider.as_deref(), Some("summary-provider"));
}

/// 连续自动压缩达上限：本次返回 `true` 并置入冷却；未越线时计数清零。
#[test]
fn consecutive_cap_enters_cooldown_and_below_trigger_resets() {
    let guard = CompactionGuard::new();
    let session = "sess-cap";
    let max = 3;

    let first = guard.begin_turn(session, 2);
    assert!(!first.cooldown_active);
    assert!(!guard.record_auto_success(session, first.turn, max));
    let second = guard.begin_turn(session, 2);
    assert!(!guard.record_auto_success(session, second.turn, max));
    assert_eq!(guard.consecutive_successes(session), 2);

    let third = guard.begin_turn(session, 2);
    assert!(
        guard.record_auto_success(session, third.turn, max),
        "第三次连续成功应触发上限"
    );
    assert_eq!(guard.consecutive_successes(session), 0, "达上限后计数清零");
    assert!(
        guard.begin_turn(session, 2).cooldown_active,
        "达上限后用本次回合号进入冷却"
    );

    // 冷却期间未越线：计数保持 0。
    guard.record_below_trigger(session);
    assert_eq!(guard.consecutive_successes(session), 0);
}

/// `max_consecutive_compactions = 0` 表示不限制。
#[test]
fn consecutive_cap_zero_means_unlimited() {
    let guard = CompactionGuard::new();
    let mut turn = guard.begin_turn("sess-unlimited", 3);
    for _ in 0..5 {
        assert!(!guard.record_auto_success("sess-unlimited", turn.turn, 0));
        turn = guard.begin_turn("sess-unlimited", 3);
    }
    assert!(!turn.cooldown_active);
}

/// 压缩目标线以 `available × target_ratio` 为基准，而非 `max_context × target_ratio`：
/// 折叠更彻底，且折叠后占用落在 available 基准目标内。
#[tokio::test]
async fn target_basis_aligns_with_available() {
    let config = LlmConfig {
        model: "session-model".into(),
        provider: Some("session-provider".into()),
        max_context_tokens: 4000,
        max_output_tokens: 600,
        ..Default::default()
    };
    // available = 4000 - 600 - 1000 = 2400；target = 2400 × 0.3 = 720。
    let system_tokens = 1000u64;
    let available = 2400u64;
    let history = turns(100); // 200 条 × 11 token = 2200
    let provider = ScriptProvider::new(vec![summary_events("s")]);
    let store = MemoryStore::default();
    let cancel = CancellationToken::new();

    let checkpoint = run_compaction(
        CompactionJob {
            session_id: "sess-1",
            history: &history,
            session_config: &config,
            system_tokens,
            policy: &policy(),
            template: &template(),
            language: SUMMARY_LANGUAGE,
            cancel: &cancel,
            force: false,
        },
        &provider,
        &store,
    )
    .await
    .expect("compaction succeeds")
    .expect("cut point exists");

    let target = (available as f64 * f64::from(policy().target_ratio)).round() as u64;
    assert_eq!(target, 720);

    // 旧窗口基准（4000 × 0.3 = 1200）会切得更少；新基准必须折得更彻底。
    let current_tokens: u64 = history
        .iter()
        .map(|message| u64::from(message.estimated_tokens))
        .sum();
    let old_cut = select_cut_point(
        &history,
        0,
        &CutPolicy {
            keep_recent_turns: policy().keep_recent_turns,
            target_tokens: (f64::from(config.max_context_tokens) * f64::from(policy().target_ratio))
                .round() as u64,
            current_tokens,
            force: false,
        },
    )
    .expect("old window basis also yields a cut");
    assert!(
        checkpoint.up_to_index > old_cut,
        "available 基准应比窗口基准折叠更多：new={} old={}",
        checkpoint.up_to_index,
        old_cut
    );

    // 折叠后占用 = 摘要伪消息 + 尾部原文，须落在 available × target_ratio 内。
    let folded = fold_history(&history, Some(&checkpoint));
    let folded_tokens: u64 = folded
        .messages
        .iter()
        .map(|message| u64::from(estimate_message_tokens(message)))
        .sum();
    assert!(
        folded_tokens <= target,
        "折叠后占用 {folded_tokens} 须 ≤ available×target_ratio（{target}）"
    );
}

/// `available_budget` 正常路径：`context − output − system`。
#[test]
fn available_budget_normal_path() {
    assert_eq!(crate::compactor::available_budget(4000, 600, 1000), 2400);
    assert_eq!(
        crate::compactor::available_budget(128_000, 40_960, 0),
        87_040
    );
}

/// `available_budget` 退化路径：`output >= context` 时不扣输出预留，
/// 避免预算归零导致触发线为 0、每回合必压（复刻 CommandCode 配置事故）。
#[test]
fn available_budget_degenerate_output_reserve() {
    assert_eq!(
        crate::compactor::available_budget(100_000, 131_072, 5_000),
        95_000
    );
    assert_eq!(crate::compactor::available_budget(200, 200, 0), 200);
    // system 本身超过窗口：预算仍为 0，由调用方的 fallback 兜底。
    assert_eq!(crate::compactor::available_budget(200, 250, 300), 0);
}
