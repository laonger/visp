use crate::message::Message;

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
