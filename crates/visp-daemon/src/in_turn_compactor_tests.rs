//! `DaemonInTurnCompactor` 测试（计划步骤 4a 的 4 条用例）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream;
use tokio_util::sync::CancellationToken;

use visp_config::LlmConfig;
use visp_core::compaction::{
    CompactionError, CompactionPolicy, InTurnCompactor, TurnSummaryRequest,
};
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};

use crate::compactor::EchoTranscript;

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
    DaemonInTurnCompactor::new(provider, &session_config(), &policy(), None)
}

#[derive(Default)]
struct RecordingEcho {
    statuses: Mutex<Vec<String>>,
    deltas: Mutex<Vec<String>>,
    finished: Mutex<bool>,
    transcript: Mutex<EchoTranscript>,
}

#[async_trait]
impl CompactionEcho for RecordingEcho {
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
        self.deltas.lock().unwrap().push(text.to_string());
        Ok(())
    }

    async fn finish_assistant(&self) -> Result<(), String> {
        *self.finished.lock().unwrap() = true;
        Ok(())
    }

    fn transcript(&self) -> EchoTranscript {
        self.transcript.lock().unwrap().clone()
    }

    async fn status(&self, text: &str) -> Result<(), String> {
        self.statuses.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

fn request() -> TurnSummaryRequest {
    TurnSummaryRequest {
        session_id: "sess-1".into(),
        project_root: std::env::temp_dir(),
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
        .summarize(request(), &cancel, None)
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

    let result = compactor.summarize(request(), &cancel, None).await;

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
        .summarize(req, &cancel, None)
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
        tokio::spawn(async move { compactor.summarize(request(), &cancel, None).await })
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

#[tokio::test]
async fn echo_receives_summary_stream() {
    let provider = Arc::new(ScriptProvider::new(vec![text_events("folded summary")]));
    let echo = Arc::new(RecordingEcho::default());
    let compactor = compactor(provider);
    let cancel = CancellationToken::new();

    let summary = compactor
        .summarize(request(), &cancel, Some(echo.as_ref()))
        .await
        .expect("summary succeeds");

    assert_eq!(summary.text, "folded summary");
    assert_eq!(
        echo.statuses.lock().unwrap().as_slice(),
        ["正在折叠本回合上下文…"],
        "摘要开始前应发一行状态"
    );
    assert_eq!(
        echo.deltas.lock().unwrap().concat(),
        "folded summary",
        "assistant 正文应逐增量透传"
    );
    assert!(*echo.finished.lock().unwrap(), "接受后应发送块结束边界");
    assert_eq!(echo.transcript().assistant, "folded summary");
}

// ── P1-18 / P2-22：模板按项目根解析、按会话缓存 ─────────────────────────

fn write_template(root: &std::path::Path, relative: &str, marker: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(
            "=== system ===\n{marker}\n\n\
             === user ===\n{{prev_summary}}\n{{messages}}\n\
             {{target_tokens}}\n{{language}}\n"
        ),
    )
    .unwrap();
}

async fn summarize_with_project_root(
    compactor: &DaemonInTurnCompactor,
    request: TurnSummaryRequest,
) -> visp_core::compaction::TurnSummary {
    compactor
        .summarize(request, &CancellationToken::new(), None)
        .await
        .expect("summary succeeds")
}

#[tokio::test]
async fn in_turn_template_resolves_from_project_root() {
    // 会话项目根与进程 cwd 无关：请求携带 project_root，模板必须在这里解析。
    let project_root = tempfile::TempDir::new().unwrap();
    write_template(
        project_root.path(),
        "config/summary.md",
        "PROJECT-ROOT-MARKER",
    );

    let provider = Arc::new(ScriptProvider::new(vec![text_events("summary")]));
    let compactor = DaemonInTurnCompactor::new(
        provider.clone(),
        &session_config(),
        &policy(),
        Some("config/summary.md".into()),
    );

    let mut req = request();
    req.project_root = project_root.path().to_path_buf();
    summarize_with_project_root(&compactor, req).await;

    let recorded = &provider.requests()[0];
    assert!(
        recorded.messages[0].content.contains("PROJECT-ROOT-MARKER"),
        "in-turn 应加载项目根下的自定义模板而非内置模板"
    );
}

#[tokio::test]
async fn in_turn_template_cached_per_session() {
    let project_root = tempfile::TempDir::new().unwrap();
    write_template(project_root.path(), "summary.md", "VERSION-ONE");
    let provider = Arc::new(ScriptProvider::new(vec![
        text_events("s1"),
        text_events("s1-again"),
        text_events("s2"),
    ]));
    let compactor = DaemonInTurnCompactor::new(
        provider.clone(),
        &session_config(),
        &policy(),
        Some("summary.md".into()),
    );

    let mut s1 = request();
    s1.session_id = "sess-1".into();
    s1.project_root = project_root.path().to_path_buf();
    summarize_with_project_root(&compactor, s1.clone()).await;

    // 会话内改模板不生效：第二次摘要仍用首次加载的模板。
    write_template(project_root.path(), "summary.md", "VERSION-TWO");
    summarize_with_project_root(&compactor, s1).await;

    let s2 = TurnSummaryRequest {
        session_id: "sess-2".into(),
        project_root: project_root.path().to_path_buf(),
        ..request()
    };
    summarize_with_project_root(&compactor, s2).await;

    let requests = provider.requests();
    assert!(requests[0].messages[0].content.contains("VERSION-ONE"));
    assert!(
        requests[1].messages[0].content.contains("VERSION-ONE"),
        "同一会话应复用缓存模板"
    );
    assert!(
        requests[2].messages[0].content.contains("VERSION-TWO"),
        "新会话按自己的生命周期加载当前模板"
    );
}

#[tokio::test]
async fn template_path_helper_consistent_across_entries() {
    use crate::turn_start_hook::DaemonTurnStartHook;
    use visp_config::{DaemonConfig, SummaryTemplateCache, load_summary_template};

    let project_root = tempfile::TempDir::new().unwrap();
    write_template(project_root.path(), "summary.md", "SHARED-MARKER");

    let mut config = DaemonConfig::default();
    config.compaction.summary_template_path = Some("summary.md".into());
    let cache = Arc::new(SummaryTemplateCache::new());

    // 入口 1：turn-start 钩子。
    let hook = DaemonTurnStartHook::with_template_cache(Arc::new(config.clone()), cache.clone());
    let (hook_template, warnings) = hook.template_for("sess-1", project_root.path());
    assert!(warnings.is_empty());
    assert!(hook_template.system.contains("SHARED-MARKER"));

    // 入口 2：手动压缩（`load_summary_template`）。
    let (manual_template, warnings) = load_summary_template(
        project_root.path(),
        config.compaction.summary_template_path.as_deref(),
    );
    assert!(warnings.is_empty());
    assert_eq!(manual_template.version_tag(), hook_template.version_tag());

    // 入口 3：in-turn 执行器（与钩子共享缓存）。
    let provider = Arc::new(ScriptProvider::new(vec![text_events("summary")]));
    let compactor = DaemonInTurnCompactor::with_template_cache(
        provider.clone(),
        &session_config(),
        &policy(),
        config.compaction.summary_template_path.clone(),
        cache,
    );
    let mut req = request();
    req.session_id = "sess-1".into();
    req.project_root = project_root.path().to_path_buf();
    summarize_with_project_root(&compactor, req).await;
    assert!(
        provider.requests()[0].messages[0]
            .content
            .contains("SHARED-MARKER"),
        "三个入口必须解析到同一份项目根模板"
    );
}
