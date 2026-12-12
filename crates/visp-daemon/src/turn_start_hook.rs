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

use std::sync::Arc;

use async_trait::async_trait;

use visp_agent::turn_start::TurnStartHook;
use visp_config::{DaemonConfig, SummaryTemplate};
use visp_core::agent::{AgentKind, AgentLoopContext};
use visp_core::provider::LlmProvider;
use visp_db::SqliteSessionStore;

use crate::compaction_trigger::{TriggerOutcome, maybe_compact_at_turn_start};
use crate::compactor::{compaction_guard, policy_from_section};
use crate::prompt_snapshot::snapshot_estimated_tokens;

/// daemon 侧的回合起点钩子。
///
/// 持有 `Arc<DaemonConfig>` 快照，在 daemon 启动构造 `Orchestrator` 之后注入。
/// 注意：`/reload` 不重建 `Orchestrator`，因此修改 `[compaction]` 节需重启 daemon
/// 才生效（与其他启动期配置一致）。
pub struct DaemonTurnStartHook {
    config: Arc<DaemonConfig>,
}

impl DaemonTurnStartHook {
    pub fn new(config: Arc<DaemonConfig>) -> Self {
        Self { config }
    }
}

#[async_trait]
impl TurnStartHook for DaemonTurnStartHook {
    async fn before_turn(&self, ctx: &mut AgentLoopContext, provider: Arc<dyn LlmProvider>) {
        // 压缩关闭：完全不碰 ctx（system_tokens_override 也保持不变）。
        if !self.config.compaction.enabled {
            return;
        }

        // 子 agent 不参与自动压缩。
        if ctx.agent_kind != AgentKind::Primary {
            return;
        }

        // 先同步策略，maybe_compact_at_turn_start 内部依赖 ctx.compaction。
        ctx.compaction = policy_from_section(&self.config.compaction);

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

        // 模板路径相对项目根（与会话 project_path 对齐，这里用工作目录）。
        let template_path = self
            .config
            .compaction
            .summary_template_path
            .as_ref()
            .map(|relative| ctx.working_dir.join(relative));
        let (template, warnings) = SummaryTemplate::load(template_path.as_deref());
        for warning in warnings {
            tracing::warn!(
                session_id = %ctx.session_id,
                %warning,
                "compaction summary template fallback"
            );
        }

        // 查不到 system token 真值时回退为 None（由触发层自行估算）。
        let system_tokens = snapshot_estimated_tokens(&store, &ctx.config, &ctx.working_dir);

        let outcome = maybe_compact_at_turn_start(
            ctx,
            provider.as_ref(),
            &store,
            &template,
            system_tokens,
            compaction_guard(),
        )
        .await;

        match &outcome {
            TriggerOutcome::BelowTrigger | TriggerOutcome::Disabled => {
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
            max_summary_tokens: 123,
            timeout_secs: 9,
            failure_cooldown_turns: 5,
            summary_provider: None,
            summary_model: None,
            summary_max_context_tokens: 0,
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
        }
    }

    #[tokio::test]
    async fn disabled_leaves_ctx_untouched() {
        let mut config = DaemonConfig::default();
        config.compaction.enabled = false;
        let hook = DaemonTurnStartHook::new(Arc::new(config));

        let mut ctx = test_ctx(AgentKind::Primary);
        let before = ctx.compaction.clone();
        hook.before_turn(&mut ctx, Arc::new(UnreachableProvider))
            .await;

        assert_eq!(ctx.compaction, before, "disabled must not rewrite policy");
        assert_eq!(
            ctx.system_tokens_override,
            Some(999),
            "disabled must not touch system_tokens_override"
        );
    }

    #[tokio::test]
    async fn sub_agent_is_skipped() {
        // enabled=true，但非 Primary 必须在打开 store 之前直接返回。
        let mut config = DaemonConfig::default();
        config.compaction.enabled = true;
        let hook = DaemonTurnStartHook::new(Arc::new(config));

        let mut ctx = test_ctx(AgentKind::Sub);
        let before = ctx.compaction.clone();
        hook.before_turn(&mut ctx, Arc::new(UnreachableProvider))
            .await;

        assert_eq!(ctx.compaction, before, "sub agent must not rewrite policy");
        assert_eq!(
            ctx.system_tokens_override,
            Some(999),
            "sub agent must not touch system_tokens_override"
        );
    }
}
