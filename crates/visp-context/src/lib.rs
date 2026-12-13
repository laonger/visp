use visp_core::context::ContextTrimmer;
use visp_core::message::Message;
use visp_core::message::Role;
use visp_core::message::ToolCallRequest;
use visp_core::message::estimate_message_tokens;

/// 上下文层工具输出截断上限（字符）：每条 Tool 消息进入 prompt 前最多保留 8000 字符。
///
/// 与工具层 `visp-tools::truncate` 的字节上限（100KB）分属两层；Daemon 装配复用本常量，
/// 不再单独定义（P0-4 起「上下文层 8000 字符」为唯一口径）。
pub const TOOL_OUTPUT_MAX_CHARS: usize = 8_000;
const PROTECTED_HEAD_TURNS: usize = 5;
const PROTECTED_TAIL_TURNS: usize = 10;

/// 默认的对话历史裁剪器（`PruningTrimmer` 的兜底回退）。
///
/// 基于索引的剪裁（[`trimmer::PruningTrimmer`]）回收不足或未启用时使用。
/// 超预算时保留 HEAD / TAIL 保护轮次、丢弃中间全部轮次；
/// 若 HEAD+TAIL 仍超预算则进一步退化为 `keep_head_and_tail`。
/// 最后对 Tool 消息执行 8000 字符输出截断。
pub struct DefaultContextTrimmer {
    pub head_turns: usize,
    pub tail_turns: usize,
    pub tool_output_max_chars: usize,
}

impl Default for DefaultContextTrimmer {
    fn default() -> Self {
        Self {
            head_turns: PROTECTED_HEAD_TURNS,
            tail_turns: PROTECTED_TAIL_TURNS,
            tool_output_max_chars: TOOL_OUTPUT_MAX_CHARS,
        }
    }
}

impl ContextTrimmer for DefaultContextTrimmer {
    fn trim(&self, input: visp_core::context::TrimContext<'_>) -> Vec<Message> {
        // 兜底回退：只做「保留 HEAD/TAIL 保护轮次 + 工具输出截断」，
        // 中间轮次全部丢弃；不再做按轮次逐步回收的三段式策略。
        let max_context_tokens = input.max_context_tokens;
        let system_overhead = input.system_tokens;
        let output_tokens = input.output_reserve;

        if input.history.is_empty() {
            return vec![];
        }

        // 先截断、再判预算：预算与发送视图都基于截断后的实际内容。
        let mut truncated = input.history.to_vec();
        truncate_tool_messages(&mut truncated, self.tool_output_max_chars);
        let history: &[Message] = &truncated;

        let available = calculate_available(max_context_tokens, output_tokens);
        let budget = available.saturating_sub(system_overhead);

        if budget == 0 {
            return keep_head_and_tail(history, 0, self.tool_output_max_chars);
        }

        let total_tokens = estimate_messages_tokens_for_prompt(history, self.tool_output_max_chars);
        if total_tokens <= budget {
            return history.to_vec();
        }

        let head_end = find_head_end(history, self.head_turns);
        let tail_start = find_tail_start(history, self.tail_turns);

        // HEAD 和 TAIL 重叠 → 直接使用 keep_head_and_tail。
        if head_end >= tail_start {
            return keep_head_and_tail(history, budget, self.tool_output_max_chars);
        }

        let head = &history[..head_end];
        let tail = &history[tail_start..];

        let head_tokens: u32 = head
            .iter()
            .map(|m| estimate_message_tokens_for_prompt(m, self.tool_output_max_chars))
            .sum();
        let tail_tokens: u32 = tail
            .iter()
            .map(|m| estimate_message_tokens_for_prompt(m, self.tool_output_max_chars))
            .sum();

        // 保护轮次自身已超预算 → 继续退化到 keep_head_and_tail。
        if head_tokens + tail_tokens > budget {
            return keep_head_and_tail(history, budget, self.tool_output_max_chars);
        }

        let mut result = Vec::with_capacity(head.len() + tail.len());
        result.extend_from_slice(head);
        result.extend_from_slice(tail);
        result
    }
}

// ========== 辅助函数 ==========

/// max_context_tokens 是 effective limit（含预留）
/// 只减去 max(output_tokens, 4000) 作为输出保留空间
/// output_tokens 上限为 max_context_tokens 的 75%，确保至少 25% 用于输入
pub(crate) fn calculate_available(max_context_tokens: u32, output_tokens: u32) -> u32 {
    let capped_output = output_tokens.min(max_context_tokens * 3 / 4);
    max_context_tokens.saturating_sub(capped_output.max(4_000))
}

/// 估算消息列表中每条消息在 prompt 中的实际 token 数
/// - 非 Tool 消息：直接返回 msg.estimated_tokens
/// - Tool 消息超过 max_chars：按截断后正文估算（复用 [`truncate_tool_output`] 的实际结果，
///   含 tool_call_id 等字段开销，保证与发送视图的 `estimate_message_tokens` 同口径）
pub(crate) fn estimate_message_tokens_for_prompt(msg: &Message, max_chars: usize) -> u32 {
    if msg.role == Role::Tool && msg.content.chars().count() > max_chars {
        let truncated = truncate_tool_output(&msg.content, max_chars);
        let total = visp_core::message::estimate_tokens(&truncated) + 1;
        total
            + msg
                .tool_call_id
                .as_ref()
                .map(|id| visp_core::message::estimate_tokens(id))
                .unwrap_or(0)
    } else {
        msg.estimated_tokens
    }
}

/// 批量版本
pub(crate) fn estimate_messages_tokens_for_prompt(messages: &[Message], max_chars: usize) -> u32 {
    messages
        .iter()
        .map(|m| estimate_message_tokens_for_prompt(m, max_chars))
        .sum()
}

/// 截断工具输出到 max_chars 字符（按字符计数，不是字节）
/// 使用 chars().take() 保证 Unicode 安全
pub(crate) fn truncate_tool_output(content: &str, max_chars: usize) -> String {
    if content.chars().count() <= max_chars {
        content.to_string()
    } else {
        let truncated: String = content.chars().take(max_chars).collect();
        format!("{}... (truncated)", truncated)
    }
}

/// 对超长 Tool 消息应用上下文层截断，并同步 `estimated_tokens` 为截断后口径。
///
/// `DefaultContextTrimmer` 与 `PruningTrimmer` 的快/慢路径共用：先截断、再判预算，
/// 保证「每条工具输出 ≤ 8000 字符」在常态快路径上同样成立（P0-4）。
/// 返回是否至少截断了一条消息。
pub(crate) fn truncate_tool_messages(history: &mut [Message], max_chars: usize) -> bool {
    let mut truncated_any = false;
    for message in history.iter_mut() {
        if message.role != Role::Tool {
            continue;
        }
        let truncated = truncate_tool_output(&message.content, max_chars);
        if truncated != message.content {
            message.content = truncated;
            message.estimated_tokens = estimate_message_tokens(message);
            truncated_any = true;
        }
    }
    truncated_any
}

/// 返回第 n+1 轮起点索引（轮次由 User 消息位置识别）
/// 如果不足 n 轮 User 消息，返回 history.len()
pub(crate) fn find_head_end(history: &[Message], n: usize) -> usize {
    let user_positions: Vec<usize> = history
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == Role::User)
        .map(|(i, _)| i)
        .collect();

    if user_positions.len() <= n {
        return history.len();
    }
    user_positions[n]
}

/// 返回倒数第 n 轮起点索引（轮次由 User 消息位置识别）
/// 如果不足 n 轮，返回 0
pub(crate) fn find_tail_start(history: &[Message], n: usize) -> usize {
    let user_positions: Vec<usize> = history
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == Role::User)
        .map(|(i, _)| i)
        .collect();

    let len = user_positions.len();
    if len < n {
        return 0;
    }
    user_positions[len - n]
}

/// 极端情况：HEAD+TAIL 已超预算时使用。
/// 保留首条 User + 尾部最近消息，过滤孤立 ToolResult。
pub(crate) fn keep_head_and_tail(
    history: &[Message],
    budget: u32,
    max_chars: usize,
) -> Vec<Message> {
    if history.is_empty() {
        return vec![];
    }

    // 找到第一条 User 消息
    let first_user_idx = match history.iter().position(|m| m.role == Role::User) {
        Some(idx) => idx,
        None => return vec![],
    };

    let first_user_tokens = estimate_message_tokens_for_prompt(&history[first_user_idx], max_chars);
    if first_user_tokens > budget {
        return vec![history[first_user_idx].clone()];
    }

    let mut remaining = budget - first_user_tokens;
    let mut tail_indices: Vec<usize> = Vec::new();
    let mut confirmed_tool_ids: Vec<String> = Vec::new();

    // 从尾往前遍历
    for i in (first_user_idx + 1..history.len()).rev() {
        let msg = &history[i];
        let tokens = estimate_message_tokens_for_prompt(msg, max_chars);
        if tokens <= remaining {
            tail_indices.push(i);
            remaining -= tokens;
            // 收集 Assistant 消息的 tool_calls
            if msg.role == Role::Assistant
                && let Some(ref calls) = msg.tool_calls
            {
                for call in calls {
                    confirmed_tool_ids.push(call.id.clone());
                }
            }
        }
    }

    // 反转得到原始顺序
    tail_indices.reverse();

    // 构建 confirmed_tool_ids 集合（被保留的 assistant tool_calls 需要对应的 tool_result）
    let confirmed_ids_set: std::collections::HashSet<&str> =
        confirmed_tool_ids.iter().map(|s| s.as_str()).collect();

    // 收集结果中实际存在的 tool_call_ids（从 Tool 消息）
    let mut present_tool_call_ids: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    for &i in &tail_indices {
        let msg = &history[i];
        if msg.role == Role::Tool
            && let Some(ref call_id) = msg.tool_call_id
        {
            present_tool_call_ids.insert(call_id.clone());
        }
    }

    // 过滤：移除孤儿 ToolResult 和孤儿 ToolCall
    let filtered_indices: Vec<usize> = tail_indices
        .into_iter()
        .filter(|&i| {
            let msg = &history[i];
            if msg.role == Role::Tool {
                // orphan ToolResult：没有匹配的 assistant tool_call
                if let Some(ref call_id) = msg.tool_call_id {
                    return confirmed_ids_set.contains(call_id.as_str());
                }
                return false;
            }
            if msg.role == Role::Assistant
                && let Some(ref calls) = msg.tool_calls
            {
                // orphan ToolCall：assistant tool_calls 存在但 tool_result 不在结果中
                // 如果所有 tool_calls 的 id 都不在 present_tool_call_ids 中，过滤掉这个 assistant
                let any_result_present =
                    calls.iter().any(|c| present_tool_call_ids.contains(&c.id));
                if !any_result_present {
                    return false;
                }
            }
            true
        })
        .collect();

    // 构建结果
    let mut result = vec![history[first_user_idx].clone()];

    if let Some(&first_tail_idx) = filtered_indices.first() {
        if first_tail_idx > first_user_idx + 1 {
            result.push(Message::system(
                "[... earlier messages omitted due to context limit ...]",
            ));
        }
        for &i in &filtered_indices {
            result.push(history[i].clone());
        }
    }

    // 修复：将 assistant 消息的 tool_calls 中，没有对应 tool_result 的条目移除。
    // 防止因部分 tool_result 被裁剪导致 API 400 错误
    // ("An assistant message with 'tool_calls' must be followed by tool messages")
    let result_tool_ids: std::collections::HashSet<String> = result
        .iter()
        .filter(|m| m.role == Role::Tool)
        .filter_map(|m| m.tool_call_id.clone())
        .collect();

    for msg in &mut result {
        if msg.role == Role::Assistant
            && let Some(ref calls) = msg.tool_calls.clone()
        {
            let valid: Vec<ToolCallRequest> = calls
                .iter()
                .filter(|c| result_tool_ids.contains(&c.id))
                .cloned()
                .collect();
            if valid.is_empty() {
                msg.tool_calls = None;
            } else if valid.len() < calls.len() {
                msg.tool_calls = Some(valid);
            }
        }
    }

    result
}

#[cfg(test)]
mod tests;

pub mod compaction;
pub mod engine;
pub mod index;
pub mod strategies;
pub mod trimmer;
