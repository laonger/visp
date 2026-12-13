//! `TurnStartHook` 的 daemon 实现：回合起点自动压缩。
//!
//! `visp-agent` 的 `Orchestrator` 在每回合 `run_agent_loop`（首次 LLM 请求）
//! 之前调用本钩子。钩子负责：
//! 1. 把 `daemon.toml` 的 `[compaction]` 策略写入 `ctx.compaction`；
//! 2. 从 prompt 快照表按 `(provider, model, cwd)` 取 system 段真实 token 数
//!    并写入 `ctx.system_tokens_override`；
//! 3. 占用越过触发线时执行自动压缩，使本回合首个 LLM 请求直接使用折叠视图。
//!
//! 钩子运行在回合关键路径上，失败不得阻断回合：所有 IO 失败（打开 store、
//! 模板回退、system token 缺失）都只 `tracing::warn!` 并降级处理，压缩失败
//! 由 [`maybe_compact_at_turn_start`] 内部吞掉并返回 [`TriggerOutcome::Failed`]。
//! 子 agent（`AgentKind::Sub`）直接跳过，不参与压缩。

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use visp_agent::turn_start::TurnStartHook;
use visp_config::{DaemonConfig, SummaryTemplate, SummaryTemplateCache};
use visp_core::agent::{AgentEvent, AgentEventFrame, AgentKind, AgentLoopContext};
use visp_core::bus::{BusEvent, EventPublisher};
use visp_core::provider::LlmProvider;
use visp_core::session::SessionManager;
use visp_db::SqliteSessionStore;

use crate::compaction_trigger::{TriggerOutcome, maybe_compact_at_turn_start_with_echo};
use crate::compactor::{
    CompactionEcho, EchoTranscript, SUMMARY_SYSTEM_ECHO_TITLE, compaction_guard,
    policy_from_section,
};
use crate::prompt_snapshot::snapshot_estimated_tokens;

/// 自动压缩回显出口：发布到事件总线（仅显示域）。
///
/// 帧带会话 id、`agent_name` 留空，与普通 agent 帧共享同一 Chat 流；同时记录
/// 三段原文供压缩成功后落库。
struct BusEcho {
    publisher: Arc<dyn EventPublisher>,
    session_id: String,
    transcript: Mutex<EchoTranscript>,
}

impl BusEcho {
    fn publish(&self, event: AgentEvent) {
        self.publisher.publish(BusEvent::Frame(AgentEventFrame {
            event,
            session_id: self.session_id.clone(),
            agent_name: String::new(),
            parent_session_id: None,
            parent_session_name: None,
        }));
    }
}

#[async_trait]
impl CompactionEcho for BusEcho {
    async fn system(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().system = text.to_string();
        self.publish(AgentEvent::TextDelta(format!(
            "{SUMMARY_SYSTEM_ECHO_TITLE}\n{text}"
        )));
        Ok(())
    }

    async fn user(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().user = text.to_string();
        self.publish(AgentEvent::UserMessage(text.to_string()));
        Ok(())
    }

    async fn assistant_delta(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().assistant.push_str(text);
        self.publish(AgentEvent::TextDelta(text.to_string()));
        Ok(())
    }

    async fn finish_assistant(&self) -> Result<(), String> {
        // 空 UserMessage 只作显示边界：TUI 先 flush 当前 assistant 块，
        // 空内容不会产生任何 ChatLine；不进 DB、不回放。
        self.publish(AgentEvent::UserMessage(String::new()));
        Ok(())
    }

    fn transcript(&self) -> EchoTranscript {
        self.transcript.lock().unwrap().clone()
    }

    async fn status(&self, text: &str) -> Result<(), String> {
        self.publish(AgentEvent::StatusUpdate(text.to_string()));
        Ok(())
    }
}

/// daemon 侧的回合起点钩子。
///
/// 持有 `Arc<DaemonConfig>` 快照，在 daemon 启动构造 `Orchestrator` 之后注入。
/// 注意：`/reload` 不重建 `Orchestrator`，因此修改 `[compaction]` 节需重启 daemon
/// 才生效（与其他启动期配置一致）。
pub struct DaemonTurnStartHook {
    config: Arc<DaemonConfig>,
    /// 会话级模板缓存（P2-22）：与回合内执行器共享同一实例。
    templates: Arc<SummaryTemplateCache>,
}

impl DaemonTurnStartHook {
    pub fn new(config: Arc<DaemonConfig>) -> Self {
        Self::with_template_cache(config, Arc::new(SummaryTemplateCache::new()))
    }

    /// 与 [`Self::new`] 相同，但复用外部模板缓存（daemon 装配时与回合内
    /// 执行器共享，保证同一会话模板只加载一次）。
    pub fn with_template_cache(
        config: Arc<DaemonConfig>,
        templates: Arc<SummaryTemplateCache>,
    ) -> Self {
        Self { config, templates }
    }

    /// 按会话项目根取模板（P1-18），命中缓存时不重复读盘（P2-22）。
    pub(crate) fn template_for(
        &self,
        session_id: &str,
        project_root: &Path,
    ) -> (Arc<SummaryTemplate>, Vec<String>) {
        self.templates.get_or_load(
            session_id,
            project_root,
            self.config.compaction.summary_template_path.as_deref(),
        )
    }
}

#[async_trait]
impl TurnStartHook for DaemonTurnStartHook {
    async fn before_turn(&self, ctx: &mut AgentLoopContext, provider: Arc<dyn LlmProvider>) {
        // 先同步策略：回合内压缩对子 agent 同样需要 `in_turn` 子策略，
        // 且子 agent 无回合起点压缩，不能因主压缩开关而丢失该策略。
        // 主开关关闭时 `policy_from_section` 会把 `in_turn.enabled` 一并关掉。
        ctx.compaction = policy_from_section(&self.config.compaction);

        // 回合内摘要回显：在早退分支之前写入本回合上下文，使主/子 agent 的
        // 回合内折叠都能把摘要流推给 TUI（无事件总线时保持 `None`）。echo 随
        // `ctx` 在本回合结束时一并释放，不跨会话共享。
        ctx.in_turn_echo =
            ctx.event_publisher
                .clone()
                .map(|publisher| -> Arc<dyn CompactionEcho> {
                    Arc::new(BusEcho {
                        publisher,
                        session_id: ctx.session_id.clone(),
                        transcript: Mutex::new(EchoTranscript::default()),
                    })
                });

        // 压缩关闭：主 agent 也不执行回合起点压缩。
        if !self.config.compaction.enabled {
            return;
        }

        // 子 agent 不参与回合起点自动压缩（回合内压缩由 core 按配置判定）。
        if ctx.agent_kind != AgentKind::Primary {
            return;
        }

        // checkpoint 与 prompt 快照都落在 sqlite；memory 驱动或无持久化时降级跳过。
        let store = match SqliteSessionStore::open(&self.config.storage.path) {
            Ok(store) => store,
            Err(error) => {
                tracing::warn!(
                    session_id = %ctx.session_id,
                    %error,
                    "turn-start compaction skipped: open store failed"
                );
                return;
            }
        };

        // 模板路径相对项目根（P1-18）：`ctx.working_dir` 即会话 project_path；
        // 模板按会话缓存（P2-22），首个回合读盘，后续回合命中缓存。
        let (template, warnings) = self.template_for(&ctx.session_id, &ctx.working_dir);
        for warning in warnings {
            tracing::warn!(
                session_id = %ctx.session_id,
                %warning,
                "compaction summary template fallback"
            );
        }

        // 查不到 system token 真值时回退为 None（由触发层自行估算）。
        let system_tokens = snapshot_estimated_tokens(&store, &ctx.config, &ctx.working_dir);

        // 回显通道：发布到当前回合的事件总线（有 UI 连接时）；事务/落库入口
        // 复用同一 sqlite store（SessionManager 同时转发 checkpoint 能力）。
        let echo = ctx.event_publisher.clone().map(|publisher| BusEcho {
            publisher,
            session_id: ctx.session_id.clone(),
            transcript: Mutex::new(EchoTranscript::default()),
        });
        let sessions = SessionManager::new(store);

        let outcome = maybe_compact_at_turn_start_with_echo(
            ctx,
            provider.as_ref(),
            &sessions,
            template.as_ref(),
            system_tokens,
            compaction_guard(),
            echo.as_ref().map(|echo| echo as &dyn CompactionEcho),
            Some(&sessions),
        )
        .await;

        match &outcome {
            TriggerOutcome::BelowTrigger
            | TriggerOutcome::Disabled
            | TriggerOutcome::TooFewMessages => {
                tracing::debug!(
                    session_id = %ctx.session_id,
                    ?outcome,
                    "turn-start compaction skipped"
                );
            }
            TriggerOutcome::Cooldown | TriggerOutcome::Busy | TriggerOutcome::NoCutPoint => {
                tracing::warn!(
                    session_id = %ctx.session_id,
                    ?outcome,
                    "turn-start compaction skipped"
                );
            }
            TriggerOutcome::Compacted { covered, .. } => {
                tracing::info!(
                    session_id = %ctx.session_id,
                    covered,
                    "turn-start compaction applied"
                );
            }
            TriggerOutcome::Failed(error) => {
                tracing::warn!(
                    session_id = %ctx.session_id,
                    %error,
                    "turn-start compaction failed"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;

    use async_trait::async_trait;
    use futures::Stream;
    use tokio_util::sync::CancellationToken;

    use visp_config::DaemonConfig;
    use visp_core::agent::{AgentKind, AgentLoopContext};
    use visp_core::compaction::CompactionPolicy;
    use visp_core::context::NoopTrimmer;
    use visp_core::error::LlmError;
    use visp_core::message::{Message, ToolDefinition};
    use visp_core::provider::{ChatEvent, LlmConfig, LlmProvider};

    use super::*;

    /// 不会被调用的 provider：验证「提前返回」分支不应触碰 LLM。
    struct UnreachableProvider;

    #[async_trait]
    impl LlmProvider for UnreachableProvider {
        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[ToolDefinition],
            _config: &LlmConfig,
            _cancel: &CancellationToken,
        ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError>
        {
            panic!("turn-start hook must not call the provider in skip branches")
        }
    }

    fn sentinel_policy() -> CompactionPolicy {
        CompactionPolicy {
            enabled: true,
            trigger_ratio: 0.42,
            target_ratio: 0.13,
            keep_recent_turns: 7,
            min_messages: 0,
            max_summary_tokens: 123,
            timeout_secs: 9,
            failure_cooldown_turns: 5,
            max_consecutive_compactions: 3,
            summary_provider: None,
            summary_model: None,
            summary_max_context_tokens: 0,
            in_turn: Default::default(),
        }
    }

    fn test_ctx(agent_kind: AgentKind) -> AgentLoopContext {
        AgentLoopContext {
            session_id: "sess-hook".into(),
            history: Vec::new(),
            working_dir: PathBuf::from("/tmp"),
            config: LlmConfig::default(),
            cancel_token: CancellationToken::new(),
            context_trimmer: Arc::new(NoopTrimmer),
            global_tx: None,
            permission_rules: None,
            bash_confirm_mode: true,
            agent_kind,
            depth: 0,
            parent_session_id: "sess-hook".into(),
            anchor_prompt_tokens: None,
            pending_append_tokens: 0,
            next_message_seq: 1,
            checkpoint: None,
            system_tokens_override: Some(999),
            compaction: sentinel_policy(),
            event_publisher: None,
            turn_start_index: 0,
            turn_fold_state: Default::default(),
            in_turn_compactor: None,
            in_turn_echo: None,
        }
    }

    #[tokio::test]
    async fn disabled_leaves_ctx_untouched() {
        let mut config = DaemonConfig::default();
        config.compaction.enabled = false;
        let hook = DaemonTurnStartHook::new(Arc::new(config));

        let mut ctx = test_ctx(AgentKind::Primary);
        hook.before_turn(&mut ctx, Arc::new(UnreachableProvider))
            .await;

        // 主开关关闭：策略仍会下发，但压缩（含回合内）一并停用。
        assert!(!ctx.compaction.enabled, "disabled must map enabled=false");
        assert!(
            !ctx.compaction.in_turn.enabled,
            "master switch off must also disable in-turn compaction"
        );
        assert_eq!(
            ctx.system_tokens_override,
            Some(999),
            "disabled must not touch system_tokens_override"
        );
    }

    #[tokio::test]
    async fn sub_agent_gets_in_turn_policy_but_skips_turn_start() {
        // enabled=true，但非 Primary 必须在打开 store 之前直接返回；
        // 回合内压缩策略仍需下发（子 agent 无回合起点压缩）。
        let mut config = DaemonConfig::default();
        config.compaction.enabled = true;
        let hook = DaemonTurnStartHook::new(Arc::new(config.clone()));

        let mut ctx = test_ctx(AgentKind::Sub);
        hook.before_turn(&mut ctx, Arc::new(UnreachableProvider))
            .await;

        assert_eq!(
            ctx.compaction,
            policy_from_section(&config.compaction),
            "sub agent must receive in-turn policy"
        );
        assert!(
            ctx.compaction.in_turn.enabled,
            "in-turn policy reaches sub agent"
        );
        assert_eq!(
            ctx.system_tokens_override,
            Some(999),
            "sub agent must not touch system_tokens_override"
        );
    }

    #[derive(Default)]
    struct RecordingPublisher {
        events: Mutex<Vec<AgentEvent>>,
    }

    impl EventPublisher for RecordingPublisher {
        fn publish(&self, event: BusEvent) {
            if let BusEvent::Frame(frame) = event {
                self.events.lock().unwrap().push(frame.event);
            }
        }
    }

    #[tokio::test]
    async fn hook_populates_ctx_echo_per_turn() {
        let mut config = DaemonConfig::default();
        // 关闭压缩以走早退分支：验证 echo 在 disabled/子 agent 早退之前写入。
        config.compaction.enabled = false;
        let hook = DaemonTurnStartHook::new(Arc::new(config));

        // 两个会话各自一份上下文与事件总线：echo 必须各归各的，互不串流。
        let publisher_a = Arc::new(RecordingPublisher::default());
        let mut ctx_a = test_ctx(AgentKind::Primary);
        ctx_a.session_id = "sess-a".into();
        ctx_a.event_publisher = Some(publisher_a.clone());
        hook.before_turn(&mut ctx_a, Arc::new(UnreachableProvider))
            .await;

        let publisher_b = Arc::new(RecordingPublisher::default());
        let mut ctx_b = test_ctx(AgentKind::Primary);
        ctx_b.session_id = "sess-b".into();
        ctx_b.event_publisher = Some(publisher_b.clone());
        hook.before_turn(&mut ctx_b, Arc::new(UnreachableProvider))
            .await;

        let echo_a = ctx_a.in_turn_echo.clone().expect("A 的 echo 应已写入");
        let echo_b = ctx_b.in_turn_echo.clone().expect("B 的 echo 应已写入");
        assert_eq!(echo_a.transcript(), EchoTranscript::default());
        echo_a.status("A 折叠中").await.expect("status reachable");
        echo_b.status("B 折叠中").await.expect("status reachable");
        assert!(matches!(
            publisher_a.events.lock().unwrap().as_slice(),
            [AgentEvent::StatusUpdate(text)] if text == "A 折叠中"
        ));
        assert!(matches!(
            publisher_b.events.lock().unwrap().as_slice(),
            [AgentEvent::StatusUpdate(text)] if text == "B 折叠中"
        ));

        // 无事件总线：本回合 echo 为 None（不残留其他回合的 echo）。
        let mut ctx_none = test_ctx(AgentKind::Primary);
        hook.before_turn(&mut ctx_none, Arc::new(UnreachableProvider))
            .await;
        assert!(ctx_none.in_turn_echo.is_none());
    }
}
