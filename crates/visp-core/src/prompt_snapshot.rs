//! system prompt 快照构建（纯拼接，无 IO）。
//!
//! 产出「每次真实发送给 LLM 的 system 部分」的稳定文本快照 + tools JSON，
//! 用于对 system prompt / tools 定义做可复现的一致性校验。
//! 组装顺序与真实发送路径（`agent_loop` → `PromptBuilder::build`）保持一致，
//! 日期固定为 [`SNAPSHOT_DATE`]，history 为空。

use std::path::Path;
use std::sync::Arc;

use crate::agent::{AgentKind, render_tool_guide};
use crate::context::{ContextTrimmer, NoopTrimmer};
use crate::prompt::PromptBuilder;
use crate::tool_registry::ToolRegistry;

/// 快照使用的固定日期，保证输出可复现。
pub const SNAPSHOT_DATE: &str = "2000-01-01";

/// 一次「system 部分」快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPromptSnapshot {
    /// 真实发送的 system message 文本（`messages[0].content`）。
    pub system_content: String,
    /// 随请求发送的 tools 定义 JSON；无工具时为空串。
    pub tools_json: String,
}

/// 构建 system prompt 快照。
///
/// 参数与 [`PromptBuilder::build`] 对齐，便于复用真实组装逻辑：
/// 内部先按 `agent_loop` 的顺序把 `render_tool_guide` 拼到模板后，
/// 再以空 history、固定日期 [`SNAPSHOT_DATE`] 调用 `PromptBuilder::build`，
/// 取 `messages[0].content` 作为 `system_content`。
#[allow(clippy::too_many_arguments)]
pub fn build_system_snapshot(
    system_template: &str,
    rules: &str,
    tool_registry: &ToolRegistry,
    working_dir: &Path,
    agent_kind: AgentKind,
    max_context_tokens: u32,
    output_tokens: u32,
    trimmer: Option<&Arc<dyn ContextTrimmer + Send + Sync>>,
) -> SystemPromptSnapshot {
    let tool_guide = render_tool_guide(tool_registry);
    let enriched_template = if tool_guide.is_empty() {
        system_template.to_string()
    } else {
        format!("{system_template}{tool_guide}")
    };

    // history 为空，trimmer 实际不会被裁剪任何消息；未提供时使用 Noop。
    let noop = NoopTrimmer;
    let trimmer_ref: &dyn ContextTrimmer = match trimmer {
        Some(t) => t.as_ref(),
        None => &noop,
    };

    let messages = PromptBuilder::build(
        &enriched_template,
        rules,
        &[],
        working_dir,
        SNAPSHOT_DATE,
        agent_kind,
        Some(max_context_tokens),
        output_tokens,
        trimmer_ref,
    );
    let system_content = messages
        .into_iter()
        .next()
        .map(|m| m.content)
        .unwrap_or_default();

    let definitions = tool_registry.definitions();
    let tools_json = if definitions.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&definitions).unwrap_or_default()
    };

    SystemPromptSnapshot {
        system_content,
        tools_json,
    }
}

#[cfg(test)]
#[path = "prompt_snapshot_tests.rs"]
mod tests;
