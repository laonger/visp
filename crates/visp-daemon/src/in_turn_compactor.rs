//! 回合内压缩执行器（daemon 侧）：`InTurnCompactor` 的实现。
//!
//! 设计 §4：visp-core 定义 `InTurnCompactor` 接口，daemon 实现注入。执行器
//! 只负责把 core 已组装好的回合段摘要请求渲染为 prompt、调用摘要模型并返回
//! 正文与 usage；触发判定、切割点选择、折叠状态维护全部在 core。
//!
//! 复用 [`crate::compactor`] 的既有例程（不做逻辑复制）：
//! - [`summary_call_config`]：会话配置 + `[compaction]` 的 model/provider 覆盖，
//!   固定 `temperature = 0`；
//! - [`summarize_with_retry`]：空正文最多重试一次，非空正文照常接受（不做
//!   长度验收，与回合起点压缩语义一致）；
//! - 内置摘要模板 `DEFAULT_SUMMARY_TEMPLATE`（经 `SummaryTemplate` 加载）。
//!
//! 回显：回合内摘要与回合起点压缩一致，摘要流推送到 TUI。echo 由
//! [`crate::turn_start_hook`] 每回合填入共享槽位（[`InTurnEchoSlot`]），执行器
//! 调用时读出并透传给 [`summarize_with_retry`]；失败路径已经流出的文本不回收。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplate};
use visp_context::compaction::render_summary_prompt;
use visp_core::compaction::{
    CompactionError, CompactionPolicy, InTurnCompactor, SummaryInput, TurnSummary,
    TurnSummaryRequest,
};
use visp_core::message::Message;
use visp_core::provider::LlmProvider;

use crate::compactor::{
    CompactionEcho, SUMMARY_LANGUAGE, log_echo_error, summarize_with_retry, summary_call_config,
};

/// 回合内摘要回显槽位：由 turn-start 钩子每回合写入当前回合的 echo。
///
/// 钩子与执行器装配期互不知晓对方，通过该共享槽位解耦：钩子持有写入端，
/// 执行器持有同一 `Arc` 的读取端。槽位内的 echo 只在单个回合内有效。
pub type InTurnEchoSlot = Arc<Mutex<Option<Arc<dyn CompactionEcho>>>>;

/// 创建空槽位（装配期由 daemon 各注入点共享同一个 `Arc`）。
pub fn new_echo_slot() -> InTurnEchoSlot {
    Arc::new(Mutex::new(None))
}

/// daemon 侧的回合内摘要执行器。
///
/// 构造时固定 provider、摘要调用配置（含 `[compaction]` 的 model/provider
/// 覆盖与 `temperature = 0`）、超时与模板；不持有会话可变状态，可安全共享。
pub struct DaemonInTurnCompactor {
    provider: Arc<dyn LlmProvider>,
    /// 摘要调用配置（已应用 `summary_model` / `summary_provider` 覆盖）。
    call_config: LlmConfig,
    /// 摘要调用空闲超时（复用 `[compaction] timeout_secs`；距上一个流事件
    /// 超过该秒数即失败）。
    timeout_secs: u64,
    /// 摘要模板（复用回合起点压缩的内置模板 / 覆盖文件）。
    template: SummaryTemplate,
    /// 摘要输出语言。
    language: String,
    /// 当前回合的回显出口（由 turn-start 钩子写入）。
    echo_slot: InTurnEchoSlot,
}

impl DaemonInTurnCompactor {
    /// `session_config` 提供默认 model/provider；`policy` 提供摘要专用覆盖与超时。
    pub fn new(
        provider: Arc<dyn LlmProvider>,
        session_config: &LlmConfig,
        policy: &CompactionPolicy,
        template: SummaryTemplate,
        echo_slot: InTurnEchoSlot,
    ) -> Self {
        Self {
            provider,
            call_config: summary_call_config(session_config, policy),
            timeout_secs: policy.timeout_secs,
            template,
            language: SUMMARY_LANGUAGE.to_string(),
            echo_slot,
        }
    }
}

#[async_trait]
impl InTurnCompactor for DaemonInTurnCompactor {
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        cancel: &CancellationToken,
    ) -> Result<TurnSummary, CompactionError> {
        // `segment` 已由 core 的 `build_turn_summary_input` 序列化（含本回合
        // user 请求与上一份回合摘要）；`prev_turn_summary` 仍传入模板的
        // `{prev_summary}` 占位符，与回合起点压缩对 `prev_summary` 的处理一致。
        let input = SummaryInput {
            prev_summary: request.prev_turn_summary,
            messages_text: request.segment,
            dropped_count: 0,
            estimated_tokens: 0,
        };
        let prompt = render_summary_prompt(
            &self.template.system,
            &self.template.user,
            &input,
            &self.language,
            u64::from(request.target_tokens),
        )
        .map_err(|error| CompactionError::Template(error.to_string()))?;

        let messages = [Message::system(prompt.system), Message::user(prompt.user)];
        // 读出本回合 echo（clone 后立即释放锁，避免跨 await 持锁）。
        let echo = self.echo_slot.lock().unwrap().clone();
        if let Some(echo) = echo.as_ref() {
            log_echo_error("status", echo.status("正在折叠本回合上下文…").await);
        }
        let (text, input_tokens, output_tokens) = summarize_with_retry(
            self.provider.as_ref(),
            &messages,
            &self.call_config,
            cancel,
            self.timeout_secs,
            echo.as_deref(),
        )
        .await?;

        Ok(TurnSummary {
            text,
            input_tokens,
            output_tokens,
        })
    }
}

#[cfg(test)]
#[path = "in_turn_compactor_tests.rs"]
mod tests;
