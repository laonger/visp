//! `DaemonInTurnCompactor` 测试（计划步骤 4a 的 4 条用例）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream;
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplate};
use visp_core::compaction::{
    CompactionError, CompactionPolicy, InTurnCompactor, TurnSummaryRequest,
};
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use super::*;

// ── 测试替身 ──────────────────────────────────────────────────────────────

enum Script {
    Events(Vec<ChatEvent>),
    Hang,
}

#[derive(Clone)]
struct RecordedRequest {
    messages: Vec<Message>,
    tools: Vec<ToolDefinition>,
    temperature: f64,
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
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        _cancel: &CancellationToken,
    ) -> Result<
        std::pin::Pin<Box<dyn futures::Stream<Item = Result<ChatEvent, LlmError>> + Send>>,
        LlmError,
    > {
        self.requests.lock().unwrap().push(RecordedRequest {
            messages: messages.to_vec(),
            tools: tools.to_vec(),
            temperature: config.temperature,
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
        }
    }
}

fn session_config() -> LlmConfig {
    LlmConfig {
        model: "session-model".into(),
        provider: Some("session-provider".into()),
        max_context_tokens: 8_000,
        max_output_tokens: 1_000,
        ..Default::default()
    }
}

fn policy() -> CompactionPolicy {
    CompactionPolicy {
        enabled: true,
        timeout_secs: 1,
        ..Default::default()
    }
}

fn compactor(provider: Arc<ScriptProvider>) -> DaemonInTurnCompactor {
    DaemonInTurnCompactor::new(
        provider,
        &session_config(),
        &policy(),
        SummaryTemplate::builtin(),
    )
}

fn request() -> TurnSummaryRequest {
    TurnSummaryRequest {
        turn_user_request: "do the thing".into(),
        segment: "[turn] user: do the thing\n[2] assistant: step-one".into(),
        prev_turn_summary: None,
        target_tokens: 500,
    }
}

fn text_events(text: &str) -> Script {
    Script::Events(vec![
        ChatEvent::TextDelta(text.to_string()),
        ChatEvent::UsageInfo {
            input_tokens: 12,
            output_tokens: 7,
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

// ── 4 条用例 ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn summarize_returns_text_and_usage() {
    let provider = Arc::new(ScriptProvider::new(vec![text_events("  folded summary  ")]));
    let compactor = compactor(provider.clone());
    let cancel = CancellationToken::new();

    let summary = compactor
        .summarize(request(), &cancel)
        .await
        .expect("summary succeeds");

    assert_eq!(summary.text, "folded summary", "正文应 trim");
    assert_eq!(summary.input_tokens, 12);
    assert_eq!(summary.output_tokens, 7);
    assert_eq!(provider.calls(), 1);

    let recorded = &provider.requests()[0];
    assert!(recorded.tools.is_empty(), "摘要调用不注入工具");
    assert_eq!(recorded.temperature, 0.0, "摘要调用固定 temperature=0");
}

#[tokio::test]
async fn empty_output_retries_then_errors() {
    // 两次空正文：重试一次后仍为空 → EmptySummary。
    let provider = Arc::new(ScriptProvider::new(vec![
        text_events("   "),
        text_events(""),
    ]));
    let compactor = compactor(provider.clone());
    let cancel = CancellationToken::new();

    let result = compactor.summarize(request(), &cancel).await;

    assert!(
        matches!(result, Err(CompactionError::EmptySummary)),
        "空正文重试后应返回 EmptySummary: {result:?}"
    );
    assert_eq!(provider.calls(), 2, "应重试一次（共两次调用）");
}

#[tokio::test]
async fn prev_summary_used_in_prompt() {
    let provider = Arc::new(ScriptProvider::new(vec![text_events("updated summary")]));
    let compactor = compactor(provider.clone());
    let cancel = CancellationToken::new();

    let mut req = request();
    req.prev_turn_summary = Some("PREVIOUS-TURN-SUMMARY".into());
    compactor
        .summarize(req, &cancel)
        .await
        .expect("summary succeeds");

    let recorded = &provider.requests()[0];
    let rendered: String = recorded
        .messages
        .iter()
        .map(|message| message.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("PREVIOUS-TURN-SUMMARY"),
        "上一份回合摘要应出现在渲染后的 prompt 中"
    );
}

#[tokio::test]
async fn cancel_aborts_promptly() {
    let provider = Arc::new(ScriptProvider::new(vec![Script::Hang]));
    let compactor = Arc::new(compactor(provider));
    let cancel = CancellationToken::new();

    let handle = {
        let compactor = compactor.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move { compactor.summarize(request(), &cancel).await })
    };

    // 让摘要调用进入挂起状态后再取消。
    tokio::time::sleep(Duration::from_millis(20)).await;
    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("cancel must abort promptly")
        .expect("task joins");

    assert!(
        matches!(result, Err(CompactionError::Cancelled)),
        "取消应返回 Cancelled: {result:?}"
    );
}
