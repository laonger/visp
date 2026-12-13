//! 摘要 prompt 模板：内置常量与文件覆盖加载（设计 §5 O4 决策 A，计划步骤 4b）。
//!
//! 模板分两段，由 `=== system ===` / `=== user ===` 行分隔：
//! - system 段固定压缩器角色与硬约束；
//! - user 段承载四个占位符：`{prev_summary}`、`{messages}`、`{target_tokens}`、`{language}`。
//!
//! 覆盖文件整份替换内置模板（不做分段合并）。文件缺失/不可读、分段头或任一
//! 必需占位符缺失时，回退内置模板并返回 warning（不阻断压缩）；warning 与
//! [`crate::config::validate_compaction_section`] 一样以 `Vec<String>` 形式返回，
//! 便于调用方统一写入日志通道。

use std::path::Path;

use sha2::{Digest, Sha256};

/// 内置模板的版本标签（写入 checkpoint 的 `template_version` 审计字段）。
pub const DEFAULT_SUMMARY_TEMPLATE_VERSION: &str = "v1";

/// 模板必需占位符（设计 §5）。
pub const REQUIRED_PLACEHOLDERS: [&str; 4] = [
    "{prev_summary}",
    "{messages}",
    "{target_tokens}",
    "{language}",
];

/// system / user 分段头。
const SYSTEM_HEADER: &str = "=== system ===";
const USER_HEADER: &str = "=== user ===";

/// 内置摘要模板（版本 `v1`），随二进制发布，零配置可用。
pub const DEFAULT_SUMMARY_TEMPLATE: &str = r#"=== system ===
You are the context compaction engine of a coding assistant. Fold the earlier part of the conversation into one durable, structured summary that a future session can resume from.

Hard constraints:
- Output only the structured Markdown summary: no preamble, no questions, no tool calls.
- Never invent facts. Preserve file paths, identifiers, commands, errors and decisions verbatim.
- Keep unresolved tasks, current state and concrete next steps; drop redundancy and chatter.
- Use the requested output language.

=== user ===
{prev_summary}
Conversation fragment to fold:
{messages}

Write the summary in {language}, at most about {target_tokens} tokens. Keep the section structure stable across compactions.
"#;

/// 已加载的摘要模板（system 段 + user 段 + 版本标签）。
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryTemplate {
    /// system 段：压缩器角色与硬约束。
    pub system: String,
    /// user 段：待渲染的四个占位符模板。
    pub user: String,
    /// 版本标签：内置为 `v1`，覆盖文件为内容 sha256 前 8 位十六进制。
    version: String,
}

impl SummaryTemplate {
    /// 内置模板（版本 `v1`）。
    pub fn builtin() -> Self {
        let (system, user) =
            split_sections(DEFAULT_SUMMARY_TEMPLATE).expect("builtin summary template is valid");
        Self {
            system,
            user,
            version: DEFAULT_SUMMARY_TEMPLATE_VERSION.to_string(),
        }
    }

    /// 加载摘要模板：`None` → 内置；`Some(path)` → 读取覆盖文件。
    ///
    /// 文件缺失/不可读、分段头缺失、必需占位符缺失时回退内置模板，
    /// 并返回一条 warning（与 [`crate::config::validate_compaction_section`] 同型）。
    pub fn load(path: Option<&Path>) -> (Self, Vec<String>) {
        let Some(path) = path else {
            return (Self::builtin(), Vec::new());
        };

        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) => {
                return (
                    Self::builtin(),
                    vec![format!(
                        "failed to read summary template {}: {error}; \
                         falling back to builtin {DEFAULT_SUMMARY_TEMPLATE_VERSION}",
                        path.display()
                    )],
                );
            }
        };

        let Some((system, user)) = split_sections(&content) else {
            return (
                Self::builtin(),
                vec![format!(
                    "summary template {} is missing the `{SYSTEM_HEADER}` / `{USER_HEADER}` \
                     section headers; falling back to builtin {DEFAULT_SUMMARY_TEMPLATE_VERSION}",
                    path.display()
                )],
            );
        };

        if let Some(missing) = REQUIRED_PLACEHOLDERS
            .iter()
            .find(|placeholder| !content.contains(**placeholder))
        {
            return (
                Self::builtin(),
                vec![format!(
                    "summary template {} is missing required placeholder {missing}; \
                     falling back to builtin {DEFAULT_SUMMARY_TEMPLATE_VERSION}",
                    path.display()
                )],
            );
        }

        // P1-11：渲染器要求 `{messages}` 位于 user 段；加载期提前到同一口径，
        // 避免只在 system 段时加载通过、运行期每次失败进冷却。
        if !user.contains("{messages}") {
            return (
                Self::builtin(),
                vec![format!(
                    "summary template {} places {{messages}} outside the user 段: \
                     `{{messages}}` must be in the user 段 (conversation body); \
                     falling back to builtin {DEFAULT_SUMMARY_TEMPLATE_VERSION}",
                    path.display()
                )],
            );
        }

        let version = content_hash_tag(&content);
        (
            Self {
                system,
                user,
                version,
            },
            Vec::new(),
        )
    }

    /// 版本标签：内置为 `v1`，覆盖文件为内容 sha256 前 8 位十六进制。
    pub fn version_tag(&self) -> String {
        self.version.clone()
    }

    /// 渲染模板，返回 `(system, user)` 两段。
    ///
    /// 占位符单遍替换，已被代入的内容不会被再次替换（避免消息正文里的
    /// 字面 `{language}` 等被二次展开）。`prev_summary` 为空时原样留空。
    pub fn render(
        &self,
        prev_summary: &str,
        messages: &str,
        target_tokens: u64,
        language: &str,
    ) -> (String, String) {
        (
            fill_placeholders(
                &self.system,
                prev_summary,
                messages,
                target_tokens,
                language,
            ),
            fill_placeholders(&self.user, prev_summary, messages, target_tokens, language),
        )
    }
}

/// 拆分 `=== system ===` / `=== user ===` 两段并去除首尾空白。
fn split_sections(content: &str) -> Option<(String, String)> {
    let rest = content.trim_start().strip_prefix(SYSTEM_HEADER)?;
    let (system, user) = rest.split_once(USER_HEADER)?;
    Some((system.trim().to_string(), user.trim().to_string()))
}

/// 覆盖文件内容的版本标签：sha256 前 8 位十六进制。
fn content_hash_tag(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    let hex = format!("{digest:x}");
    hex[..8].to_string()
}

/// 单遍替换四个占位符；未知的 `{...}` 原样保留。
fn fill_placeholders(
    template: &str,
    prev_summary: &str,
    messages: &str,
    target_tokens: u64,
    language: &str,
) -> String {
    const PLACEHOLDERS: [(&str, usize); 4] = [
        ("{prev_summary}", 14),
        ("{messages}", 10),
        ("{target_tokens}", 15),
        ("{language}", 10),
    ];

    let target = target_tokens.to_string();
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(&(placeholder, len)) = PLACEHOLDERS
            .iter()
            .find(|(placeholder, _)| tail.starts_with(placeholder))
        else {
            out.push('{');
            rest = &tail[1..];
            continue;
        };
        let value = match placeholder {
            "{prev_summary}" => prev_summary,
            "{messages}" => messages,
            "{target_tokens}" => target.as_str(),
            _ => language,
        };
        out.push_str(value);
        rest = &tail[len..];
    }
    out.push_str(rest);
    out
}
