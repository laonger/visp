//! 剪裁引擎：预算判定 + 贪心回收 + 占位符生成。
//!
//! 每次 LLM 调用前由 `PruningTrimmer` 调用 [`PruningEngine::prune`]：
//! 占用超过预算线时，按策略优先级贪心挑选条目，生成对 tool 结果消息的
//! 占位符替换计划。本模块只产出计划，不修改 history。
//!
//! 设计见 `docs/design/2026-12-10-context-pruning-design.md` §5.4。

use std::collections::HashSet;

use visp_core::context::TrimContext;
use visp_core::message::{Message, Role, estimate_message_tokens};

use crate::index::ContextIndex;
use crate::strategies::{
    DuplicatePruner, PruneCandidate, PruneReason, PruneScanContext, PruneStrategy,
    QueryStalePruner, StaleFilePruner,
};

/// 剪裁计划：待替换的消息与预计回收 token 数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrunePlan {
    pub replacements: Vec<PruneReplacement>,
    pub reclaimed_tokens: u32,
}

/// 单条消息的占位符替换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneReplacement {
    pub message_id: u64,
    pub placeholder: String,
}

/// 剪裁引擎参数。
#[derive(Debug, Clone, Copy)]
pub struct PruningEngine {
    /// 触发剪裁的额外安全余量（token）。
    pub safety_margin_tokens: u32,
    /// 单个候选至少回收的 token 数，低于则跳过（不值得破坏 prompt cache）。
    pub min_reclaim_tokens: u32,
}

impl Default for PruningEngine {
    fn default() -> Self {
        // 对齐设计默认值：min_reclaim 4096；safety margin 取 2500（headroom 下限）。
        Self {
            safety_margin_tokens: 2_500,
            min_reclaim_tokens: 4_096,
        }
    }
}

/// 计算预算缺口（token）。
///
/// 返回 `None` 表示未超过触发线、无需剪裁；否则返回需要回收的 token 数。
///
/// 公式：
/// - `available = max_context_tokens - output_reserve - system_tokens`
/// - `projected = anchor + max(pending, 0)`；锚点缺失时对 history 逐条估算
/// - `projected <= available + safety_margin` → `None`
/// - 否则 `deficit = projected - (available - safety_margin)`
///
/// 由 [`PruningEngine::prune`] 与 `PruningTrimmer` 共用，避免公式分叉。
pub fn compute_deficit(input: &TrimContext<'_>, safety_margin: u32) -> Option<u32> {
    let available = input
        .max_context_tokens
        .saturating_sub(input.output_reserve)
        .saturating_sub(input.system_tokens);

    // 占用估算：有 usage 锚点时用「锚点 + 追加量」，否则保守地整段累加。
    let projected = match input.anchor_prompt_tokens {
        Some(anchor) => anchor.saturating_add(pending_tokens(input.pending_append_tokens)),
        None => input
            .history
            .iter()
            .map(estimate_message_tokens)
            .fold(0u32, u32::saturating_add),
    };

    // 未超过「可用预算 + 安全余量」→ 不剪。
    if projected <= available.saturating_add(safety_margin) {
        return None;
    }

    let budget_line = available.saturating_sub(safety_margin);
    Some(projected.saturating_sub(budget_line))
}

impl PruningEngine {
    /// 评估并生成剪裁计划。
    pub fn prune(
        &self,
        input: &TrimContext<'_>,
        index: &ContextIndex,
        history: &[Message],
    ) -> PrunePlan {
        let Some(deficit) = compute_deficit(input, self.safety_margin_tokens) else {
            return PrunePlan::default();
        };

        // 三策略合并候选，按 priority 升序（1 最高）。
        let entries = index.entries();
        let snapshot = PruneScanContext {
            entries: &entries,
            current_revision: index.current_revision(),
        };
        let stale_file = StaleFilePruner;
        let duplicate = DuplicatePruner;
        let query_stale = QueryStalePruner;
        let strategies: [&dyn PruneStrategy; 3] = [&stale_file, &duplicate, &query_stale];
        let mut candidates: Vec<PruneCandidate> = strategies
            .iter()
            .flat_map(|strategy| strategy.collect(&snapshot))
            .collect();
        candidates.sort_by_key(|candidate| candidate.priority);

        // 贪心回收：同一消息只替换一次，累计到覆盖 deficit 即停。
        let mut plan = PrunePlan::default();
        let mut used_messages: HashSet<u64> = HashSet::new();
        for candidate in candidates {
            if plan.reclaimed_tokens >= deficit {
                break;
            }
            if used_messages.contains(&candidate.message_id) {
                continue;
            }
            let Some(message) = find_tool_message(history, candidate.message_id) else {
                continue;
            };
            let tool_name = index
                .entry(candidate.entry_id)
                .map(|entry| entry.tool_name)
                .unwrap_or_else(|| "tool".to_string());
            let placeholder_text = placeholder(&tool_name, candidate.reason);

            // 回收量与 deficit 同口径：按 prompt 实际可见内容估算（超长工具输出
            // 先按 8000 字符截断），并扣除占位符自身占用——净回收才是账本真实缩减量，
            // 否则高估回收会导致剪裁不足、反复触发（P1-5）。
            let reclaim =
                crate::estimate_message_tokens_for_prompt(message, crate::TOOL_OUTPUT_MAX_CHARS)
                    .saturating_sub(placeholder_tokens(message, &placeholder_text));
            if reclaim < self.min_reclaim_tokens {
                continue;
            }

            used_messages.insert(candidate.message_id);
            plan.replacements.push(PruneReplacement {
                message_id: candidate.message_id,
                placeholder: placeholder_text,
            });
            plan.reclaimed_tokens = plan.reclaimed_tokens.saturating_add(reclaim);
        }
        plan
    }
}

/// 占位符消息自身占用的 token 估算（正文 + role 开销 + tool_call_id）。
fn placeholder_tokens(message: &Message, placeholder: &str) -> u32 {
    visp_core::message::estimate_tokens(placeholder)
        + 1
        + message
            .tool_call_id
            .as_deref()
            .map(visp_core::message::estimate_tokens)
            .unwrap_or(0)
}

fn pending_tokens(pending: i64) -> u32 {
    if pending <= 0 {
        0
    } else {
        u32::try_from(pending).unwrap_or(u32::MAX)
    }
}

fn find_tool_message(history: &[Message], message_id: u64) -> Option<&Message> {
    history
        .iter()
        .find(|message| message.role == Role::Tool && message.message_id == message_id)
}

fn placeholder(tool_name: &str, reason: PruneReason) -> String {
    format!(
        "[Tool output pruned: {tool_name} — {}]",
        reason.description()
    )
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
