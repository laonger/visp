use visp_core::context::ContextTrimmer;
use visp_core::message::Message;
use visp_core::message::Role;
use visp_core::message::ToolCallRequest;
use visp_core::message::estimate_message_tokens;

const TOOL_OUTPUT_MAX_CHARS: usize = 8_000;
const PROTECTED_HEAD_TURNS: usize = 5;
const PROTECTED_TAIL_TURNS: usize = 10;

/// 默认的对话历史裁剪器
///
/// 使用三段式策略（HEAD + MIDDLE（drop_old_turns）+ TAIL）进行裁剪，
/// 极端情况回退到 keep_head_and_tail。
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
        // 本步行为保持不变：继续沿用原三段式策略的四个入参。
        // anchor_prompt_tokens / pending_append_tokens 暂未使用，留待后续剪裁调度接入。
        let history = input.history;
        let max_context_tokens = input.max_context_tokens;
        let system_overhead = input.system_tokens;
        let output_tokens = input.output_reserve;

        if history.is_empty() {
            return vec![];
        }

        let available = calculate_available(max_context_tokens, output_tokens);
        let budget = available.saturating_sub(system_overhead);

        let result = if budget == 0 {
            keep_head_and_tail(history, 0, self.tool_output_max_chars)
        } else {
            let total_tokens =
                estimate_messages_tokens_for_prompt(history, self.tool_output_max_chars);
            if total_tokens <= budget {
                history.to_vec()
            } else {
                let head_end = find_head_end(history, self.head_turns);
                let tail_start = find_tail_start(history, self.tail_turns);

                // HEAD 和 TAIL 重叠 → 使用 keep_head_and_tail
                if head_end >= tail_start {
                    keep_head_and_tail(history, budget, self.tool_output_max_chars)
                } else {
                    let head = &history[..head_end];
                    let middle = &history[head_end..tail_start];
                    let tail = &history[tail_start..];

                    let head_tokens: u32 = head
                        .iter()
                        .map(|m| estimate_message_tokens_for_prompt(m, self.tool_output_max_chars))
                        .sum();
                    let tail_tokens: u32 = tail
                        .iter()
                        .map(|m| estimate_message_tokens_for_prompt(m, self.tool_output_max_chars))
                        .sum();

                    if head_tokens + tail_tokens > budget {
                        keep_head_and_tail(history, budget, self.tool_output_max_chars)
                    } else {
                        let mid_budget = budget - head_tokens - tail_tokens;
                        let trimmed_middle =
                            drop_old_turns(middle, mid_budget, self.tool_output_max_chars);

                        let mut result =
                            Vec::with_capacity(head.len() + trimmed_middle.len() + tail.len());
                        result.extend_from_slice(head);
                        result.extend(trimmed_middle);
                        result.extend_from_slice(tail);
                        result
                    }
                }
            }
        };

        // 裁剪完成后，对 Tool 消息执行输出截断
        let mut result = result;
        for msg in &mut result {
            if msg.role == Role::Tool {
                let truncated = truncate_tool_output(&msg.content, self.tool_output_max_chars);
                if truncated != msg.content {
                    msg.content = truncated;
                    msg.estimated_tokens = estimate_message_tokens(msg);
                }
            }
        }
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
/// - Tool 消息超过 max_chars：按截断后长度估算
pub(crate) fn estimate_message_tokens_for_prompt(msg: &Message, max_chars: usize) -> u32 {
    if msg.role == Role::Tool && msg.content.chars().count() > max_chars {
        ((max_chars as f64 / 4.0).ceil() as u32) + 1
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

/// 从前往后删除完整轮次，直到预算满足或无可删除。
/// 一个"轮次"从 User 开始到下一个 User 之前结束。
/// 返回裁剪后的消息列表。
pub(crate) fn drop_old_turns(messages: &[Message], budget: u32, max_chars: usize) -> Vec<Message> {
    if messages.is_empty() {
        return vec![];
    }

    let mut tokens = estimate_messages_tokens_for_prompt(messages, max_chars);
    if tokens <= budget {
        return messages.to_vec();
    }

    let mut start = 0;
    loop {
        // 找到第一个 User
        let first_user = messages[start..].iter().position(|m| m.role == Role::User);
        let Some(first_idx) = first_user.map(|i| i + start) else {
            break;
        };

        // 找到第二个 User（轮次边界）
        let second_user = messages[first_idx + 1..]
            .iter()
            .position(|m| m.role == Role::User);
        let Some(boundary) = second_user.map(|i| i + first_idx + 1) else {
            break; // 不足一个完整轮次
        };

        // 删除 messages[start..boundary]
        let removed_tokens: u32 = messages[start..boundary]
            .iter()
            .map(|m| estimate_message_tokens_for_prompt(m, max_chars))
            .sum();

        start = boundary;
        tokens = tokens.saturating_sub(removed_tokens);

        if tokens <= budget {
            break;
        }
    }

    messages[start..].to_vec()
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

pub mod engine;
pub mod index;
pub mod strategies;
pub mod trimmer;
