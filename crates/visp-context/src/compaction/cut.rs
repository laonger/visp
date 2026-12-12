//! 压缩切割点选择。
//!
//! 切割点 `cut` 的含义：`history[0..cut)` 将交给摘要模型覆盖，`history[cut..]`
//! 作为原文保留。切割点必须落在回合边界上，且不能拆开 tool_call / tool 配对。

use visp_core::message::{Message, Role};

/// 切割点选择策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutPolicy {
    /// 切割点之后至少保留的完整回合数。
    pub keep_recent_turns: usize,
    /// 压缩后期望的上下文占用上限（通常是 `target_ratio × 窗口`）。
    pub target_tokens: u64,
    /// 当前上下文的 token 估算总量。
    pub current_tokens: u64,
    /// 强制压缩：即使当前占用已低于 `target_tokens` 也继续压缩。
    ///
    /// 手动 `/compact` 置 `true`（用户显式要求压缩），自动触发置 `false`。
    pub force: bool,
}

/// 选择压缩切割点。
///
/// 规则：
/// - 返回值必须 `> prev_up_to`（避免重复摘要已经折叠过的前缀）；
/// - 落在回合边界（下一个消息是 `user`，即上一回合的 assistant/tool 之后）；
/// - 不切开 `assistant(tool_calls)` / `tool` 配对；
/// - 优先在「切割后保留 ≥ `keep_recent_turns` 个回合」的候选里，选择最早且
///   `history[cut..]` token 量 ≤ `target_tokens` 的位置（尽量少压缩）；
/// - 若保留 `keep_recent_turns` 个回合仍超出目标，则向前（对话推进方向）扩大
///   压缩范围，允许保留更少回合，直到占用回落到目标内；
/// - `skip_context` 消息不计入保留回合，也不计入尾部占用；
/// - 没有可用候选（历史为空、全被前序 checkpoint 覆盖、回合不够）返回 `None`。
///
/// `current_tokens <= target_tokens` 表示无需压缩，直接返回 `None`；
/// 但 `policy.force` 为 `true` 时忽略该判断，折叠到最大压缩点（仅保留
/// `keep_recent_turns` 个回合）。
pub fn select_cut_point(
    history: &[Message],
    prev_up_to: usize,
    policy: &CutPolicy,
) -> Option<usize> {
    let len = history.len();
    if len == 0 {
        return None;
    }
    let below_target = policy.current_tokens > 0 && policy.target_tokens >= policy.current_tokens;
    if below_target && !policy.force {
        // 已经低于目标占用，没有压缩必要。
        return None;
    }

    let candidates: Vec<usize> = (0..len)
        .filter(|&i| i > prev_up_to)
        .filter(|&i| is_turn_start(&history[i]))
        .filter(|&i| !splits_tool_pair(history, i))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    // 满足「保留回合数下限」的最靠后候选：压缩力度最大。
    let floor_cut = candidates
        .iter()
        .rev()
        .copied()
        .find(|&cut| turns_after(history, cut) >= policy.keep_recent_turns)?;

    if below_target {
        // 只可能来自 `force`：没有触发压力，折叠到保留回合下限处的最大压缩点。
        return Some(floor_cut);
    }

    // target 高于当前总量时按当前总量处理，避免「目标比现在大」导致无意义的行为。
    let target = if policy.current_tokens > 0 {
        policy.target_tokens.min(policy.current_tokens)
    } else {
        policy.target_tokens
    };
    let tail_tokens = |cut: usize| tokens_after(history, cut);

    // 1) 在满足回合数下限的候选里，取最早且已低于目标的位置（尽量少压缩）。
    if let Some(&cut) = candidates
        .iter()
        .find(|&&cut| cut <= floor_cut && tail_tokens(cut) <= target)
    {
        return Some(cut);
    }

    // 2) 保留 keep_recent_turns 个回合仍超出目标：向前扩大压缩范围，
    //    允许保留更少回合（设计稿 §5「不满足则向前扩大压缩范围」）。
    if let Some(&cut) = candidates
        .iter()
        .find(|&&cut| cut > floor_cut && tail_tokens(cut) <= target)
    {
        return Some(cut);
    }

    // 3) 压到最后一条回合起点仍超目标：退化为最大压缩点。
    candidates.last().copied()
}

fn is_turn_start(msg: &Message) -> bool {
    msg.role == Role::User && !msg.skip_context
}

fn turns_after(history: &[Message], cut: usize) -> usize {
    history[cut..]
        .iter()
        .filter(|msg| is_turn_start(msg))
        .count()
}

/// `cut` 之后（`history[cut..]`）仍会进入上下文的 token 估算。
fn tokens_after(history: &[Message], cut: usize) -> u64 {
    history[cut..]
        .iter()
        .filter(|msg| !msg.skip_context)
        .map(|msg| u64::from(msg.estimated_tokens))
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
