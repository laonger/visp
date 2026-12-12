//! 回合内压缩的确定性部分：占用测量、触发线、守卫判定。
//!
//! 全部为纯函数，便于单测；摘要调用由 agent loop 经 [`InTurnCompactor`] 执行。
//!
//! [`InTurnCompactor`]: crate::compaction::InTurnCompactor

use crate::compaction::{InTurnPolicy, TurnFoldState};
use crate::message::{Message, estimate_message_tokens};

/// 一条消息的 token 估算：优先用已写入的估算值，缺失时按内容现算。
fn message_tokens(message: &Message) -> u64 {
    if message.estimated_tokens > 0 {
        u64::from(message.estimated_tokens)
    } else {
        u64::from(estimate_message_tokens(message))
    }
}

/// 发送视图的整段 token 估算（`skip_context` 消息不占预算）。
///
/// 无锚点时（如开局连续流错误）用作占用回退口径。
pub fn view_tokens(messages: &[Message]) -> u64 {
    messages
        .iter()
        .filter(|message| !message.skip_context)
        .map(message_tokens)
        .sum()
}

/// `history[start..end)` 中会进入摘要的 token 估算（`skip_context` 不计）。
///
/// 回合内折叠的 `reclaimed_tokens` 用该函数计算（累计值：始终从
/// `turn_start + 1` 起算），与 [`crate::compaction::select_turn_cut_point`]
/// 的估算口径一致。
pub fn segment_tokens(history: &[Message], start: usize, end: usize) -> u64 {
    let end = end.min(history.len());
    let start = start.min(end);
    history[start..end]
        .iter()
        .filter(|message| !message.skip_context)
        .map(message_tokens)
        .sum()
}

/// 触发线：`available × trigger_ratio`。
pub fn trigger_line(available_tokens: u64, trigger_ratio: f32) -> u64 {
    (available_tokens as f64 * f64::from(trigger_ratio)).round() as u64
}

/// 占用测量。
///
/// - 有锚点：`anchor + pending − 净回收 + 摘要占用`（`fold` 存在时）。
///   这是账本尚未扣减时的口径；折叠成功后调用方按净回收扣减账本，
///   此后 `anchor + pending` 本身即为折叠后的占用。
/// - 无锚点：按发送视图（已应用折叠）整段估算，`view_tokens`。
pub fn occupied_tokens(
    anchor_prompt_tokens: Option<u64>,
    pending_append_tokens: i64,
    fold: Option<&crate::compaction::TurnFold>,
    view_tokens: u64,
) -> u64 {
    match anchor_prompt_tokens {
        Some(anchor) => {
            let pending = u64::try_from(pending_append_tokens.max(0)).unwrap_or(0);
            let ledger = anchor.saturating_add(pending);
            match fold {
                Some(fold) => ledger
                    .saturating_sub(fold.reclaimed_tokens)
                    .saturating_add(fold.summary_tokens),
                None => ledger,
            }
        }
        None => view_tokens,
    }
}

/// 守卫判定：注入、开关、子 agent 开关、最小 iteration、次数上限、失败冷却。
///
/// 守卫状态独立于折叠结果：首次成功折叠前 `fold` 为 `None`，但
/// `compactions_done` / `last_failure_iteration` 已可约束后续触发。
pub fn guards_allow(
    policy: &InTurnPolicy,
    compactor_injected: bool,
    is_sub_agent: bool,
    iteration: u32,
    state: &TurnFoldState,
) -> bool {
    if !compactor_injected || !policy.enabled {
        return false;
    }
    if is_sub_agent && !policy.apply_to_sub_agents {
        return false;
    }
    if iteration < policy.min_iteration {
        return false;
    }
    if state.compactions_done >= policy.max_per_turn {
        return false;
    }
    if let Some(last_failure) = state.last_failure_iteration {
        let cooldown = usize::try_from(policy.failure_cooldown_iterations).unwrap_or(usize::MAX);
        let elapsed = (iteration as usize).saturating_sub(last_failure);
        if elapsed < cooldown {
            return false;
        }
    }
    true
}

/// 触发判定输入（由 agent loop 从 `AgentLoopContext` 投影）。
pub struct InTurnTriggerInput<'a> {
    /// 回合内压缩策略。
    pub policy: &'a InTurnPolicy,
    /// `ctx.in_turn_compactor.is_some()`。
    pub compactor_injected: bool,
    /// `ctx.agent_kind == AgentKind::Sub`。
    pub is_sub_agent: bool,
    /// 当前 iteration 号（从 1 开始）。
    pub iteration: u32,
    /// 回合内守卫状态（含当前折叠结果）。
    pub state: &'a TurnFoldState,
    /// 占用账本锚点。
    pub anchor_prompt_tokens: Option<u64>,
    /// 追加量计数器。
    pub pending_append_tokens: i64,
    /// 当前发送视图的整段估算（无锚点时使用）。
    pub view_tokens: u64,
    /// 可用预算（`available_budget` 的结果）。
    pub available_tokens: u64,
}

/// 触发判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InTurnTriggerDecision {
    /// 是否应执行回合内折叠。
    pub triggered: bool,
    /// 当前占用估算。
    pub occupied: u64,
    /// 触发线（`available × trigger_ratio`）。
    pub trigger_line: u64,
}

/// 组合守卫与占用判定：守卫全通过且 `occupied > trigger_line` 才触发。
pub fn evaluate_in_turn_trigger(input: &InTurnTriggerInput<'_>) -> InTurnTriggerDecision {
    let occupied = occupied_tokens(
        input.anchor_prompt_tokens,
        input.pending_append_tokens,
        input.state.fold.as_ref(),
        input.view_tokens,
    );
    let line = trigger_line(input.available_tokens, input.policy.trigger_ratio);
    let triggered = guards_allow(
        input.policy,
        input.compactor_injected,
        input.is_sub_agent,
        input.iteration,
        input.state,
    ) && occupied > line;
    InTurnTriggerDecision {
        triggered,
        occupied,
        trigger_line: line,
    }
}
