use std::sync::Arc;

use crate::message::{Message, Role, estimate_message_tokens};

/// 裁剪入参：一次性传入历史、占用账本与预算信息。
///
/// 由调用方（`PromptBuilder::build` / daemon 装配）在发送前构造。
/// 其中 `anchor_prompt_tokens` 与 `pending_append_tokens` 本步暂不被
/// 现有实现使用，仅为后续基于 usage 锚点的剪裁调度预留。
pub struct TrimContext<'a> {
    /// 待裁剪的对话历史（不含 system message，已过滤 skip_context）
    pub history: &'a [Message],
    /// usage 锚点（上次真实请求的 prompt tokens），`None` 表示未知
    pub anchor_prompt_tokens: Option<u32>,
    /// 锚点之后追加的消息 token 量计数器（可正可负）
    pub pending_append_tokens: i64,
    /// system prompt + rules + env context 等非历史的 token 开销
    pub system_tokens: u32,
    /// LLM 上下文窗口总大小
    pub max_context_tokens: u32,
    /// 期望的输出 token 数（输出保留空间）
    pub output_reserve: u32,
}

/// 剪裁回写：某条工具消息的正文已被替换为占位符，需要持久化到 history 原件。
///
/// 由 `ContextTrimmer::take_writebacks` 产出，调用方在 `trim` 之后、发起
/// LLM 调用之前应用（见 [`apply_trim_writebacks`]）。占位符替换持久化后，
/// 下一轮请求无需依赖索引重放，`Pruned` 终态语义成立。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimWriteback {
    /// 目标工具消息的运行时 `message_id`。
    pub message_id: u64,
    /// 替换后的占位符正文。
    pub placeholder: String,
}

/// 把剪裁产生的占位符替换写回 history 原件。
///
/// - 仅处理 `role == Tool` 且 `message_id` 匹配的消息，其余安全跳过；
/// - 首次替换时把原文移入 [`Message::pruned_original`]，摘要输入仍读原文；
/// - 同步 `estimated_tokens` 为占位符口径；
/// - 返回占用净变化（负值 = 回收），调用方可据此扣减追加量计数器。
pub fn apply_trim_writebacks(
    history: &mut [Message],
    writebacks: impl IntoIterator<Item = TrimWriteback>,
) -> i64 {
    let mut delta = 0i64;
    for writeback in writebacks {
        let Some(message) = history
            .iter_mut()
            .find(|m| m.role == Role::Tool && m.message_id == writeback.message_id)
        else {
            continue;
        };
        if message.content == writeback.placeholder {
            continue;
        }
        let before = message.estimated_tokens;
        if message.pruned_original.is_none() {
            message.pruned_original = Some(std::mem::take(&mut message.content));
        }
        message.content = writeback.placeholder;
        message.estimated_tokens = estimate_message_tokens(message);
        delta += i64::from(message.estimated_tokens) - i64::from(before);
    }
    delta
}

/// Context 裁剪器 trait
///
/// 定义对话历史裁剪的接口。实现此 trait 的类型负责根据 token 预算
/// 从对话历史中选择合适的子集，并执行工具输出截断。
///
/// 预算计算由实现内部自主完成，调用方只需传入 [`TrimContext`]。
///
/// # Send + Sync
///
/// 裁剪器实例通过 `Arc` 在多个 async task 间共享，
/// 因此要求 `Send + Sync`。
pub trait ContextTrimmer: Send + Sync {
    /// 将对话历史裁剪到上下文窗口内
    ///
    /// # 参数
    ///
    /// - `input`: 结构化的裁剪入参，见 [`TrimContext`]
    ///
    /// # 返回
    ///
    /// 裁剪后的消息列表，总 token 数 ≤ 可用预算。Tool 消息输出已在内部截断。
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message>;

    /// 取出本次 `trim` 产生、需要回写到 history 原件的占位符替换。
    ///
    /// 默认实现返回空（无剪裁的 trimmer 无需回写）。调用方应在 `trim` 之后、
    /// 发起 LLM 调用之前取走并写入 history，保证本轮 usage 锚点与持久化视图一致。
    fn take_writebacks(&self) -> Vec<TrimWriteback> {
        Vec::new()
    }

    /// 会话维度的裁剪器实例。
    ///
    /// 共享实例作为「工厂」注入时（如 daemon 的剪裁装配），返回该会话专属实例，
    /// 使索引等可变状态按 session 隔离；默认返回 `None`，调用方复用共享实例。
    fn session_trimmer(&self, _session_id: &str) -> Option<Arc<dyn ContextTrimmer + Send + Sync>> {
        None
    }

    /// 会话结束时丢弃该会话的裁剪状态（默认无状态实现，无需清理）。
    fn remove_session(&self, _session_id: &str) {}
}

/// 无操作裁剪器：直接返回原始历史，不进行任何裁剪。
/// 可作为默认值使用，或在不需裁剪的场景下使用。
pub struct NoopTrimmer;

impl ContextTrimmer for NoopTrimmer {
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message> {
        input.history.to_vec()
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
