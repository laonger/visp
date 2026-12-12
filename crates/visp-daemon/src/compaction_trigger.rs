//! 回合起点自动压缩触发（daemon 侧）。
//!
//! 在「回合起点、首个 LLM 请求之前」对 [`AgentLoopContext`] 做一次预算判定：
//! 占用超过 `available × trigger_ratio` 时执行压缩，成功后把 checkpoint 装入
//! ctx 并重置账本锚点，使本回合首个 LLM 请求直接使用折叠视图。
//!
//! 触发口径与剪裁层同源：`available` 与 `projected` 直接复用
//! [`visp_context::engine::compute_deficit`]（`safety_margin = 0`），差异只在
//! 阈值——剪裁在 `projected > available` 时动作，压缩在
//! `projected > available × trigger_ratio` 时动作。
//!
//! 失败/冷却/互斥占用只记录 `tracing::warn!`，绝不阻断回合；无论成败都释放
//! 会话级互斥锁。

use visp_config::SummaryTemplate;
use visp_context::compaction::fold_history;
use visp_context::engine::compute_deficit;
use visp_core::agent::AgentLoopContext;
use visp_core::compaction::{CheckpointStore, CompactionCheckpoint};
use visp_core::context::TrimContext;
use visp_core::message::estimate_message_tokens;
use visp_core::provider::LlmProvider;

use crate::compactor::{
    CompactionError, CompactionGuard, CompactionJob, SUMMARY_LANGUAGE, run_compaction,
};

/// 一次触发判定的量化结果（同时用于日志字段与测试断言）。
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerMeasurement {
    pub session_id: String,
    /// 当前占用（token）。
    pub occupied: u64,
    /// 可用预算（`max_context - output_reserve - system_tokens`）。
    pub available: u64,
    /// 占用率（`occupied / available`；available 为 0 时按 0/1 归一）。
    pub ratio: f32,
    /// 是否越过 `trigger_ratio` 触发线。
    pub over_trigger: bool,
}

/// 自动触发结果。
#[derive(Debug, Clone, PartialEq)]
pub enum TriggerOutcome {
    /// 自动压缩未启用。
    Disabled,
    /// 未超过触发线。
    BelowTrigger,
    /// 失败冷却窗口内，直接跳过。
    Cooldown,
    /// 会话级压缩互斥已被占用，跳过（不排队）。
    Busy,
    /// 超过触发线但没有可用切割点。
    NoCutPoint,
    /// 已成功压缩并更新 ctx。
    Compacted {
        checkpoint: CompactionCheckpoint,
        /// 本次覆盖的消息条数（`up_to_index - 前序 up_to_index`）。
        covered: usize,
    },
    /// 压缩失败（不阻断回合）。
    Failed(CompactionError),
}

/// 计算触发判定（纯函数，便于测试日志字段）。
pub fn measure_trigger(ctx: &AgentLoopContext, system_tokens: u64) -> TriggerMeasurement {
    let available = u64::from(ctx.config.max_context_tokens)
        .saturating_sub(u64::from(ctx.config.max_output_tokens))
        .saturating_sub(system_tokens);

    // 触发线 = available × trigger_ratio；用等价的 TrimContext 复用
    // `compute_deficit` 的投影口径（anchor + pending，缺失时整段估算）。
    let trigger_line = (available as f64 * f64::from(ctx.compaction.trigger_ratio)).round() as u64;
    let trigger_line_u32 = trigger_line.min(u64::from(u32::MAX)) as u32;

    let folded = fold_history(&ctx.history, ctx.checkpoint.as_ref());
    let anchor = ctx
        .anchor_prompt_tokens
        .map(|tokens| tokens.min(u64::from(u32::MAX)) as u32);

    let trim_context = TrimContext {
        history: &folded.messages,
        anchor_prompt_tokens: anchor,
        pending_append_tokens: ctx.pending_append_tokens,
        // trigger_line 已是「可用预算」的量级，故此处把 system/output 归零。
        system_tokens: 0,
        max_context_tokens: trigger_line_u32,
        output_reserve: 0,
    };
    let over_trigger = compute_deficit(&trim_context, 0).is_some();

    let occupied = match anchor {
        Some(anchor) => u64::from(anchor).saturating_add(pending_tokens(ctx.pending_append_tokens)),
        None => folded
            .messages
            .iter()
            .filter(|message| !message.skip_context)
            .map(|message| u64::from(estimate_message_tokens(message)))
            .sum(),
    };

    let ratio = if available == 0 {
        if occupied > 0 { 1.0 } else { 0.0 }
    } else {
        occupied as f32 / available as f32
    };

    TriggerMeasurement {
        session_id: ctx.session_id.clone(),
        occupied,
        available,
        ratio,
        over_trigger,
    }
}

fn pending_tokens(pending: i64) -> u64 {
    if pending <= 0 { 0 } else { pending as u64 }
}

/// 回合起点自动压缩。
///
/// 调用方应在 `start_loop` 建立 ctx 之后、追加本回合 user 消息与首次 LLM
/// 调用之前调用本函数。`system_tokens` 为 prompt 快照表按
/// `(provider, model, cwd)` 查到的 system 段真实 token 数；无论是否触发压缩，
/// 都会写入 [`AgentLoopContext::system_tokens_override`]。
#[allow(clippy::too_many_arguments)]
pub async fn maybe_compact_at_turn_start(
    ctx: &mut AgentLoopContext,
    provider: &dyn LlmProvider,
    store: &dyn CheckpointStore,
    template: &SummaryTemplate,
    system_tokens: Option<u64>,
    guard: &CompactionGuard,
) -> TriggerOutcome {
    // system token 真值每回合刷新（模型切换后随之变化）。
    if let Some(tokens) = system_tokens {
        ctx.system_tokens_override = Some(tokens);
    }

    if !ctx.compaction.enabled {
        return TriggerOutcome::Disabled;
    }

    let measurement = measure_trigger(ctx, system_tokens.unwrap_or(0));
    tracing::debug!(
        session_id = %measurement.session_id,
        occupied = measurement.occupied,
        available = measurement.available,
        ratio = measurement.ratio,
        over_trigger = measurement.over_trigger,
        "compaction trigger measured"
    );

    if !measurement.over_trigger {
        return TriggerOutcome::BelowTrigger;
    }

    let turn = guard.begin_turn(&ctx.session_id, ctx.compaction.failure_cooldown_turns);
    if turn.cooldown_active {
        tracing::warn!(
            session_id = %measurement.session_id,
            occupied = measurement.occupied,
            available = measurement.available,
            ratio = measurement.ratio,
            over_trigger = measurement.over_trigger,
            "compaction skipped: failure cooldown active"
        );
        return TriggerOutcome::Cooldown;
    }

    let Some(_lock) = guard.try_lock(&ctx.session_id) else {
        tracing::warn!(
            session_id = %measurement.session_id,
            occupied = measurement.occupied,
            available = measurement.available,
            ratio = measurement.ratio,
            over_trigger = measurement.over_trigger,
            "compaction skipped: session compaction already in progress"
        );
        return TriggerOutcome::Busy;
    };

    let prev_up_to = store
        .latest_checkpoint(&ctx.session_id)
        .ok()
        .flatten()
        .map(|checkpoint| checkpoint.up_to_index)
        .unwrap_or(0);

    let job = CompactionJob {
        session_id: &ctx.session_id,
        history: &ctx.history,
        session_config: &ctx.config,
        policy: &ctx.compaction,
        template,
        language: SUMMARY_LANGUAGE,
        cancel: &ctx.cancel_token,
        force: false,
    };
    let result = run_compaction(job, provider, store).await;

    match result {
        Ok(Some(checkpoint)) => {
            let covered = checkpoint.up_to_index.saturating_sub(prev_up_to);
            ctx.checkpoint = Some(checkpoint.clone());
            // 发送视图发生结构性变化：清空旧锚点，下一请求按折叠视图重估。
            ctx.reset_usage_anchor();
            guard.record_success(&ctx.session_id);
            tracing::info!(
                session_id = %ctx.session_id,
                up_to_index = checkpoint.up_to_index,
                covered,
                input_tokens = checkpoint.input_tokens,
                output_tokens = checkpoint.output_tokens,
                "compaction completed at turn start"
            );
            TriggerOutcome::Compacted {
                checkpoint,
                covered,
            }
        }
        Ok(None) => TriggerOutcome::NoCutPoint,
        Err(error) => {
            guard.record_failure(&ctx.session_id, turn.turn);
            tracing::warn!(
                session_id = %measurement.session_id,
                occupied = measurement.occupied,
                available = measurement.available,
                ratio = measurement.ratio,
                over_trigger = measurement.over_trigger,
                error = %error,
                "compaction failed at turn start"
            );
            TriggerOutcome::Failed(error)
        }
    }
}

#[cfg(test)]
#[path = "compaction_trigger_tests.rs"]
mod tests;
