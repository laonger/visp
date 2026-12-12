//! 回合起点钩子（daemon 注入，agent 侧只定义接口）。
//!
//! 主 agent 每回合 `start_loop` 成功后、首次 LLM 请求发出前调用一次。
//! 实现方（daemon）据此把 system prompt 的真实 token 口径写回
//! [`AgentLoopContext::system_tokens_override`]，并在占用超过阈值时执行自动压缩。
//!
//! 钩子运行在回合关键路径上，失败不得阻断回合：实现方须自行吞掉错误并只
//! `tracing::warn!`。

use std::sync::Arc;

use async_trait::async_trait;
use visp_core::agent::AgentLoopContext;
use visp_core::provider::LlmProvider;

/// 回合起点钩子。
#[async_trait]
pub trait TurnStartHook: Send + Sync {
    /// `ctx` 为本回合最终使用的 loop 上下文（模型覆盖已应用）；
    /// `provider` 为本回合实际调用的 provider（与 `ctx.config` 对应）。
    async fn before_turn(&self, ctx: &mut AgentLoopContext, provider: Arc<dyn LlmProvider>);
}
