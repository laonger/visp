//! 回合内压缩的 iteration 块切割点选择。
//!
//! 与回合起点压缩的 `visp_context::compaction::select_cut_point` 不同，这里的
//! 切割范围被限定在本回合内：`history[turn_start]` 是本回合 user 请求，永不折叠。
//!
//! 一个 iteration 块 = 一条 assistant 消息 + 其后的全部 tool 结果 + 期间插入的
//! ephemeral（system）消息。块边界只落在 assistant 消息之前，因此：
//! - 不会拆开 `assistant(tool_calls)` / `tool` 配对；
//! - ephemeral 消息永远位于块内部，不可能成为切割点。

use crate::message::{Message, Role, estimate_message_tokens};

use super::in_turn::trigger_line;

/// 摘要目标的下限：`segment_tokens − deficit` 耗尽时仍给出非零提示。
const MIN_SUMMARY_TARGET_TOKENS: u32 = 1;

/// 回合内切割点选择策略。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnCutPolicy {
    /// 切割点之后至少保留的完整 iteration 块数。
    pub keep_recent_iterations: usize,
    /// 当前上下文占用估算（口径与触发判定一致）。
    pub current_tokens: u64,
    /// 可用预算 `available = max_context - max_output - system_tokens`。
    pub available_tokens: u64,
    /// 折叠后占用必须回落到 `available × trigger_ratio` 以下。
    pub trigger_ratio: f32,
}

impl TurnCutPolicy {
    /// 折叠后的目标占用上限（`available × trigger_ratio`）。
    ///
    /// 与触发判定共用 [`trigger_line`]，避免两处取整口径漂移。
    pub fn target_tokens(&self) -> u64 {
        trigger_line(self.available_tokens, self.trigger_ratio)
    }

    /// 摘要正文的目标 token 上限（P1-6 拍板方案 B）：
    /// `min(max_summary_tokens, segment_tokens − deficit)`。
    ///
    /// `deficit = current_tokens − target_tokens()`，即当前占用超出触发线的
    /// 部分。摘要不超过该预算时，折叠后的占用必然回落到触发线以下：
    /// `current − segment + summary ≤ target`。
    ///
    /// `segment_tokens − deficit` 耗尽（deficit 大于等于段长）时夹到
    /// [`MIN_SUMMARY_TARGET_TOKENS`]，不产生 0 值提示；配置上界为 0 时
    /// 尊重配置返回 0。
    pub fn summary_target_tokens(&self, segment_tokens: u64, max_summary_tokens: u32) -> u32 {
        if max_summary_tokens == 0 {
            return 0;
        }
        let deficit = self.current_tokens.saturating_sub(self.target_tokens());
        let fold_budget = segment_tokens.saturating_sub(deficit);
        let capped = fold_budget.min(u64::from(max_summary_tokens));
        u32::try_from(capped)
            .unwrap_or(u32::MAX)
            .max(MIN_SUMMARY_TARGET_TOKENS)
    }
}

/// 选择本回合的 iteration 块切割点。
///
/// 切割点 `cut` 的含义：`history[turn_start + 1..cut)` 将被本回合摘要覆盖。
/// 规则：
/// - `cut > turn_start`，本回合 user 请求 `history[turn_start]` 永不折叠；
/// - `cut > prev_up_to`（二次折叠时从已有边界之后继续）；
/// - `cut` 落在完整 iteration 块边界（assistant 消息起点），不拆 tool 配对；
/// - `cut` 之后至少保留 `keep_recent_iterations` 个完整块；
/// - 从最旧候选点向后扫描，返回第一个使「折叠后占用 ≤
///   `available × trigger_ratio`」的切割点（达标前提下折叠量最小）；
/// - 扫到最新候选点仍不达标、或回合尚无完整块时返回 `None`（不强制折叠）。
///
/// 当前占用已低于目标（无需压缩）时同样返回 `None`。
pub fn select_turn_cut_point(
    history: &[Message],
    turn_start: usize,
    prev_up_to: usize,
    policy: &TurnCutPolicy,
) -> Option<usize> {
    if turn_start >= history.len() {
        return None;
    }

    let target = policy.target_tokens();
    if policy.current_tokens <= target {
        // 已经低于触发线，没有折叠必要。
        return None;
    }

    let start = turn_start + 1;
    if start >= history.len() {
        return None;
    }

    let blocks = iteration_blocks(history, start);
    if blocks.len() < 2 {
        // 连一个「块 + 其后边界」都不存在。
        return None;
    }

    // 每个候选边界之后还剩多少个完整块（含边界后紧邻的块）。
    let mut complete_after = vec![0usize; blocks.len() + 1];
    for i in (0..blocks.len()).rev() {
        complete_after[i] = complete_after[i + 1] + usize::from(blocks[i].complete);
    }

    for boundary in 1..blocks.len() {
        let cut = blocks[boundary].start;
        if cut <= prev_up_to {
            continue;
        }
        if complete_after[boundary] < policy.keep_recent_iterations {
            // 再往后只会保留更少块，本候选及之后的候选都不满足下限。
            continue;
        }
        if splits_tool_pair(history, cut) {
            continue;
        }
        let folded = folded_tokens(history, start, cut);
        let projected = policy.current_tokens.saturating_sub(folded);
        if projected <= target {
            return Some(cut);
        }
    }

    None
}

struct Block {
    start: usize,
    complete: bool,
}

/// 从 `from` 起按 assistant 消息切分 iteration 块。
fn iteration_blocks(history: &[Message], from: usize) -> Vec<Block> {
    let starts: Vec<usize> = (from..history.len())
        .filter(|&idx| history[idx].role == Role::Assistant)
        .collect();

    let mut blocks = Vec::with_capacity(starts.len());
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(history.len());
        blocks.push(Block {
            start,
            complete: block_complete(history, start, end),
        });
    }
    blocks
}

/// 块的 assistant 若有 tool_calls，则全部调用都必须在块内找到结果。
fn block_complete(history: &[Message], start: usize, end: usize) -> bool {
    let Some(calls) = &history[start].tool_calls else {
        return true;
    };
    calls.iter().all(|call| {
        history[start + 1..end].iter().any(|msg| {
            msg.role == Role::Tool && msg.tool_call_id.as_deref() == Some(call.id.as_str())
        })
    })
}

/// `history[start..cut)` 中会进入摘要的 token 估算。
fn folded_tokens(history: &[Message], start: usize, cut: usize) -> u64 {
    history[start..cut]
        .iter()
        .filter(|msg| !msg.skip_context)
        .map(|msg| {
            let tokens = if msg.estimated_tokens == 0 {
                estimate_message_tokens(msg)
            } else {
                msg.estimated_tokens
            };
            u64::from(tokens)
        })
        .sum()
}

/// 若 `cut` 会拆开 `assistant(tool_calls)` 与对应的 `tool` 结果，返回 `true`。
fn splits_tool_pair(history: &[Message], cut: usize) -> bool {
    use std::collections::HashMap;

    let mut result_index: HashMap<&str, usize> = HashMap::new();
    for (idx, msg) in history.iter().enumerate() {
        if msg.role == Role::Tool
            && let Some(id) = msg.tool_call_id.as_deref()
        {
            result_index.insert(id, idx);
        }
    }

    for msg in &history[..cut] {
        if msg.role == Role::Assistant
            && let Some(calls) = &msg.tool_calls
        {
            for call in calls {
                if result_index
                    .get(call.id.as_str())
                    .is_some_and(|&idx| idx >= cut)
                {
                    return true;
                }
            }
        }
    }
    false
}
