use std::path::Path;

use crate::agent::AgentKind;
use crate::message::Message;

pub struct PromptBuilder;

const USER_QUERY_INSTRUCTION: &str = "\n\n## IMPORTANT: How to ask the user to choose\n\
\n\
When you need the user to make a decision, you MUST use the [USER_QUERY] marker at the very end of your response. \
Do NOT ask the user to choose using plain text - it will not trigger the selection UI.\n\
\n\
### Use regular options when the user should pick from predefined choices:\n\
\n\
[USER_QUERY]\n\
Which approach do you prefer?\n\
- SQLite\n\
- PostgreSQL\n\
[/USER_QUERY]\n\
\n\
### You can also include options with free-form input. An \"Other\" button is always available:\n\
\n\
[USER_QUERY]\n\
What's on your mind?\n\
[/USER_QUERY]\n\
\n\
Or with some suggestions:\n\
[USER_QUERY]\n\
How should we fix this bug?\n\
- Refactor the module\n\
- Add a quick patch\n\
[/USER_QUERY]\n\
\n\
### Rules:\n\
- Marker MUST be at the very end of your response (not in the middle)\n\
- Each option MUST be on its own line starting with `- `\n\
- Options should be REAL choices, not invitations to talk\n\
- Do NOT create \"listening\" options like \"你来说说看\" or \"I'll listen\"\n\
- Only use [USER_QUERY] when you genuinely need user input\n\
- One [USER_QUERY] marker must contain exactly ONE question. If you have multiple questions, ask them one at a time and wait for the user's answer before asking the next.\n\
- An \"Other\" button is always shown for free-form input";

/// 子 agent 专用：不允许向用户提问（无 UI 通道），改为自行假设或 `[BLOCKED]` 上报。
const SUB_AGENT_INSTRUCTION: &str = "\n\n## IMPORTANT: You are a sub-agent\n\
\n\
You are a sub-agent. Do NOT emit any user-query marker - you cannot reach the user directly.\n\
\n\
When you face ambiguity:\n\
1) Prefer making a reasonable decision yourself and record it as an explicit \"Assumption:\" note in your final result.\n\
2) Only if you truly cannot proceed, end your final response with a section starting with `[BLOCKED]` describing the question, the options you considered, and all progress completed so far, so the parent agent can decide.\n\
\n\
Never end with an open-ended question.";

#[allow(clippy::too_many_arguments)]
impl PromptBuilder {
    pub fn build(
        system_template: &str,
        rules: &str,
        history: &[Message],
        working_dir: &Path,
        date_str: &str,
        agent_kind: AgentKind,
        max_context_tokens: Option<u32>,
        output_tokens: u32,
        trimmer: &dyn crate::context::ContextTrimmer,
    ) -> Vec<Message> {
        // 无账本信息的调用方（快照 / 测试）走未知锚点、零计数器。
        Self::build_with_ledger(
            system_template,
            rules,
            history,
            working_dir,
            date_str,
            agent_kind,
            max_context_tokens,
            output_tokens,
            trimmer,
            None,
            0,
            None,
        )
    }

    /// 与 [`Self::build`] 相同，但额外透传占用账本（usage 锚点 + 追加量计数器）。
    #[allow(clippy::too_many_arguments)]
    pub fn build_with_ledger(
        system_template: &str,
        rules: &str,
        history: &[Message],
        working_dir: &Path,
        date_str: &str,
        agent_kind: AgentKind,
        max_context_tokens: Option<u32>,
        output_tokens: u32,
        trimmer: &dyn crate::context::ContextTrimmer,
        anchor_prompt_tokens: Option<u32>,
        pending_append_tokens: i64,
        system_tokens_override: Option<u64>,
    ) -> Vec<Message> {
        let kind_instruction = match agent_kind {
            AgentKind::Primary => USER_QUERY_INSTRUCTION,
            AgentKind::Sub => SUB_AGENT_INSTRUCTION,
        };
        let mut system_content = match (system_template.is_empty(), rules.is_empty()) {
            (true, true) => kind_instruction.trim_start().to_string(),
            (true, false) => format!("## Instructions\n\n{rules}{kind_instruction}"),
            (false, true) => format!("{system_template}{kind_instruction}"),
            (false, false) => {
                format!("{system_template}\n\n## Instructions\n\n{rules}{kind_instruction}")
            }
        };

        let env_context = format!(
            "\n\n## Current Context\n\nDate: {date_str}\nWorking Directory: {}",
            working_dir.display()
        );
        system_content.push_str(&env_context);

        let system_msg = Message::system(system_content);
        // 折叠视图下 system 段可能被 checkpoint 摘要替代，调用方可显式覆盖
        // system 段 token 口径；未覆盖时沿用 system 消息自身的估算值。
        let system_tokens = match system_tokens_override {
            Some(tokens) => tokens.min(u64::from(u32::MAX)) as u32,
            None => system_msg.estimated_tokens,
        };

        // 过滤 skip_context 消息
        let mut filtered: Vec<Message> = history
            .iter()
            .filter(|m| !m.skip_context)
            .cloned()
            .collect();

        // 上下文裁剪（内部完成 Tool 输出截断）
        if let Some(max_ctx) = max_context_tokens {
            filtered = trimmer.trim(crate::context::TrimContext {
                history: &filtered,
                anchor_prompt_tokens,
                pending_append_tokens,
                system_tokens,
                max_context_tokens: max_ctx,
                output_reserve: output_tokens,
            });
        }

        let mut messages = vec![system_msg];
        messages.extend(filtered);
        messages
    }
}

pub use visp_config::prompt::DEFAULT_SYSTEM_PROMPT;

pub fn user_query_instruction() -> &'static str {
    USER_QUERY_INSTRUCTION
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
