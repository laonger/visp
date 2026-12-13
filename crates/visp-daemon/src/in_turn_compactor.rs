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
//! 回显：回合内摘要与回合起点压缩一致，摘要流推送到 TUI。echo 由核心按回合
//! 显式传入（来自 `AgentLoopContext.in_turn_echo`），执行器原样透传给
//! [`summarize_with_retry`]；失败路径已经流出的文本不回收。

use std::sync::Arc;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use visp_config::{LlmConfig, SummaryTemplateCache};
use visp_context::compaction::render_summary_prompt;
use visp_core::compaction::{
    CompactionEcho, CompactionError, CompactionPolicy, InTurnCompactor, SummaryInput, TurnSummary,
    TurnSummaryRequest,
};
use visp_core::message::Message;
use visp_core::provider::LlmProvider;

use crate::compactor::{
    SUMMARY_LANGUAGE, log_echo_error, summarize_with_retry, summary_call_config,
};

/// daemon 侧的回合内摘要执行器。
///
/// 构造时固定 provider、摘要调用配置（含 `[compaction]` 的 model/provider
/// 覆盖与 `temperature = 0`）、超时与模板路径；模板按会话解析并缓存
/// （P1-18 项目根基准、P2-22 会话生命周期内复用），不持有其它可变状态。
pub struct DaemonInTurnCompactor {
    provider: Arc<dyn LlmProvider>,
    /// 摘要调用配置（已应用 `summary_model` / `summary_provider` 覆盖）。
    call_config: LlmConfig,
    /// 摘要调用空闲超时（复用 `[compaction] timeout_secs`；距上一个流事件
    /// 超过该秒数即失败）。
    timeout_secs: u64,
    /// 配置里的模板相对路径（相对会话项目根）。
    summary_template_path: Option<String>,
    /// 会话级模板缓存（可与回合起点钩子共享）。
    templates: Arc<SummaryTemplateCache>,
    /// 摘要输出语言。
    language: String,
}

impl DaemonInTurnCompactor {
    /// `session_config` 提供默认 model/provider；`policy` 提供摘要专用覆盖与超时。
    pub fn new(
        provider: Arc<dyn LlmProvider>,
        session_config: &LlmConfig,
        policy: &CompactionPolicy,
        summary_template_path: Option<String>,
    ) -> Self {
        Self::with_template_cache(
            provider,
            session_config,
            policy,
            summary_template_path,
            Arc::new(SummaryTemplateCache::new()),
        )
    }

    /// 与 [`Self::new`] 相同，但复用外部模板缓存（daemon 装配时与钩子共享，
    /// 保证同一会话的模板只加载一次、fallback warning 只出现一次）。
    pub fn with_template_cache(
        provider: Arc<dyn LlmProvider>,
        session_config: &LlmConfig,
        policy: &CompactionPolicy,
        summary_template_path: Option<String>,
        templates: Arc<SummaryTemplateCache>,
    ) -> Self {
        Self {
            provider,
            call_config: summary_call_config(session_config, policy),
            timeout_secs: policy.timeout_secs,
            summary_template_path,
            templates,
            language: SUMMARY_LANGUAGE.to_string(),
        }
    }
}

#[async_trait]
impl InTurnCompactor for DaemonInTurnCompactor {
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        cancel: &CancellationToken,
        echo: Option<&dyn CompactionEcho>,
    ) -> Result<TurnSummary, CompactionError> {
        // `segment` 已由 core 的 `build_turn_summary_input` 序列化（含本回合
        // user 请求与上一份回合摘要）；`prev_turn_summary` 仍传入模板的
        // `{prev_summary}` 占位符，与回合起点压缩对 `prev_summary` 的处理一致。
        let (template, warnings) = self.templates.get_or_load(
            &request.session_id,
            &request.project_root,
            self.summary_template_path.as_deref(),
        );
        for warning in warnings {
            tracing::warn!(
                session_id = %request.session_id,
                %warning,
                "in-turn summary template fallback"
            );
        }

        let input = SummaryInput {
            prev_summary: request.prev_turn_summary,
            messages_text: request.segment,
            dropped_count: 0,
            estimated_tokens: 0,
        };
        let prompt = render_summary_prompt(
            &template.system,
            &template.user,
            &input,
            &self.language,
            u64::from(request.target_tokens),
        )
        .map_err(|error| CompactionError::Template(error.to_string()))?;

        let messages = [Message::system(prompt.system), Message::user(prompt.user)];
        if let Some(echo) = echo {
            log_echo_error("status", echo.status("正在折叠本回合上下文…").await);
        }
        let (text, input_tokens, output_tokens) = summarize_with_retry(
            self.provider.as_ref(),
            &messages,
            &self.call_config,
            cancel,
            self.timeout_secs,
            echo,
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
