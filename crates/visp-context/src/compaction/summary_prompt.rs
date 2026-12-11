//! 摘要 prompt 模板渲染。
//!
//! 为了与 `visp-config` 彻底解耦，这里直接接受 `&str` 模板，而不是配置层的
//! `SummaryTemplate`（实施计划允许该调整）。模板来源（内置常量 / 文件覆盖）
//! 由上层决定。

use std::fmt;

use crate::compaction::SummaryInput;

/// 渲染后的摘要请求（1 条 system + 1 条 user）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryPrompt {
    pub system: String,
    pub user: String,
}

/// 摘要模板渲染错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionError {
    /// 模板缺少必需占位符（当前仅 `{messages}` 是必需的）。
    MissingPlaceholder(&'static str),
}

impl fmt::Display for CompactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPlaceholder(name) => {
                write!(
                    f,
                    "summary template is missing required placeholder {{{name}}}"
                )
            }
        }
    }
}

impl std::error::Error for CompactionError {}

/// 渲染摘要 prompt。
///
/// 支持的占位符：`{prev_summary}`、`{messages}`、`{target_tokens}`、`{language}`。
/// 其中 `{prev_summary}`、`{target_tokens}`、`{language}` 为可选；`{messages}`
/// 必须出现在 user 模板中，否则返回 [`CompactionError::MissingPlaceholder`]，
/// 由调用方决定是否回退内置模板。
///
/// 占位符在 system 与 user 模板中都会被替换；未知的 `{...}` 原样保留。
/// 无前序摘要时 `{prev_summary}` 替换为空串。
pub fn render_summary_prompt(
    system_template: &str,
    user_template: &str,
    input: &SummaryInput,
    language: &str,
    target_tokens: u64,
) -> Result<SummaryPrompt, CompactionError> {
    if !user_template.contains("{messages}") {
        return Err(CompactionError::MissingPlaceholder("messages"));
    }

    let prev_summary = input.prev_summary.as_deref().unwrap_or("");
    let system = render_template(
        system_template,
        prev_summary,
        input,
        language,
        target_tokens,
    );
    let user = render_template(user_template, prev_summary, input, language, target_tokens);
    Ok(SummaryPrompt { system, user })
}

fn render_template(
    template: &str,
    prev_summary: &str,
    input: &SummaryInput,
    language: &str,
    target_tokens: u64,
) -> String {
    let target_tokens = target_tokens.to_string();
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let candidate = &rest[start..];
        let Some(end) = candidate.find('}') else {
            // 未闭合的 `{`，保持原样。
            out.push_str(candidate);
            return out;
        };
        let name = &candidate[1..end];
        match name {
            "prev_summary" => out.push_str(prev_summary),
            "messages" => out.push_str(&input.messages_text),
            "target_tokens" => out.push_str(&target_tokens),
            "language" => out.push_str(language),
            // 未知占位符原样保留。
            _ => out.push_str(&candidate[..=end]),
        }
        rest = &candidate[end + 1..];
    }
    out.push_str(rest);
    out
}
