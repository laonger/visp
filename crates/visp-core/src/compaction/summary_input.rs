//! 摘要模型输入构建。
//!
//! 把 `history[prev_up_to..cut)` 序列化为固定格式的纯文本，供摘要 prompt 的
//! `{messages}` 占位符使用。单条消息先按角色裁剪，再按总 token 上限从最旧处丢弃。

use crate::message::{Message, Role, estimate_tokens};

/// 工具输出单条最长字符数。
const TOOL_OUTPUT_MAX_CHARS: usize = 2_000;
/// 助手文本单条最长字符数。
const ASSISTANT_TEXT_MAX_CHARS: usize = 4_000;
/// 截断标记。
const TRUNCATED_SUFFIX: &str = "[truncated]";

/// 回合段摘要输入上限：摘要窗口 × 6 / 10。
const TURN_SUMMARY_WINDOW_NUMERATOR: u64 = 6;
const TURN_SUMMARY_WINDOW_DENOMINATOR: u64 = 10;

const PREV_SUMMARY_HEADER: &str = "[上一份对话摘要，请在基础上增量更新，只输出更新后的完整摘要]";
const RANGE_HEADER: &str = "[以下为本段需要压缩的对话]";

/// 摘要模型的输入。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SummaryInput {
    /// 前序 checkpoint 的摘要（增量更新时置于最前）。
    pub prev_summary: Option<String>,
    /// 序列化后的消息文本（`[seq] role: content`）。
    pub messages_text: String,
    /// 因体量限制被丢弃的消息条数。
    pub dropped_count: usize,
    /// `messages_text`（含前序摘要与固定提示）的 token 估算。
    pub estimated_tokens: u64,
}

/// 构建摘要输入。
///
/// 与计划签名的差异：显式增加了 `prev_up_to` 参数。折叠起点必须由调用方
/// （最新 checkpoint 的 `up_to_index`）给出，`history` 前缀本身无法表达
/// 「哪些消息已被前序摘要覆盖」，因此这里在计划签名基础上插入该参数。
///
/// 规则：
/// - 只处理 `history[prev_up_to..cut)`；
/// - `skip_context` 消息直接跳过；
/// - 工具输出 ≤ 2000 字符、助手文本 ≤ 4000 字符，超出部分截断并追加
///   `[truncated]`（按 `char` 边界，Unicode 安全）；
/// - 区间内首条非 `skip_context` 的 user 消息固定保留；
/// - 超过 `limit_tokens` 时从最旧消息开始丢弃，并在丢弃位置插入
///   `[N 条消息因体量省略]`；
/// - `cut <= prev_up_to` 时返回空输入。
pub fn build_summary_input(
    history: &[Message],
    prev_summary: Option<&str>,
    prev_up_to: usize,
    cut: usize,
    limit_tokens: u64,
) -> SummaryInput {
    let end = cut.min(history.len());
    let start = prev_up_to.min(end);

    let mut entries: Vec<Entry> = Vec::new();
    for (offset, msg) in history[start..end].iter().enumerate() {
        let idx = start + offset;
        if msg.skip_context {
            continue;
        }
        entries.push(Entry {
            is_user: msg.role == Role::User,
            protected: false,
            line: format!("[{idx}] {}: {}", role_name(&msg.role), message_content(msg)),
        });
    }

    // 区间内首条 user 请求固定保留，保证摘要始终知道原始任务。
    if let Some(first_user) = entries.iter().position(|entry| entry.is_user) {
        entries[first_user].protected = true;
    }

    assemble_input(entries, prev_summary, limit_tokens)
}

/// 把逐条消息扩展为回合段摘要输入。
///
/// 与 [`build_summary_input`] 的差异：
/// - 只序列化 `[turn_start + 1, cut)` 的消息，本回合 user 请求
///   `history[turn_start]` 以原文置首并受截断保护（不参与最旧优先丢弃）；
/// - `skip_context` 消息直接跳过；
/// - 单条裁剪常量与 [`build_summary_input`] 相同（工具 ≤ 2000、助手 ≤ 4000 字符）；
/// - 总预算 = 摘要窗口 × 0.6；摘要窗口取
///   `summary_max_context_tokens`，为 `0` 时跟随 `session_max_context_tokens`；
/// - `prev_turn_summary` 置首并标注增量更新（二次折叠链）。
pub fn build_turn_summary_input(
    history: &[Message],
    turn_start: usize,
    cut: usize,
    prev_turn_summary: Option<&str>,
    summary_max_context_tokens: u64,
    session_max_context_tokens: u64,
) -> SummaryInput {
    let window = if summary_max_context_tokens > 0 {
        summary_max_context_tokens
    } else {
        session_max_context_tokens
    };
    let limit_tokens =
        window.saturating_mul(TURN_SUMMARY_WINDOW_NUMERATOR) / TURN_SUMMARY_WINDOW_DENOMINATOR;

    let mut entries: Vec<Entry> = Vec::new();

    // 本回合 user 请求原文置首；受保护，不会被最旧优先丢弃规则裁掉。
    if let Some(request) = history.get(turn_start) {
        entries.push(Entry {
            is_user: true,
            protected: true,
            line: format!("[turn] user: {}", request.content),
        });
    }

    let end = cut.min(history.len());
    let start = turn_start.saturating_add(1).min(end);
    for (offset, msg) in history[start..end].iter().enumerate() {
        if msg.skip_context {
            continue;
        }
        let idx = start + offset;
        entries.push(Entry {
            is_user: msg.role == Role::User,
            protected: false,
            line: format!("[{idx}] {}: {}", role_name(&msg.role), message_content(msg)),
        });
    }

    assemble_input(entries, prev_turn_summary, limit_tokens)
}

/// 按最旧优先规则丢弃可裁剪条目，渲染最终文本。
fn assemble_input(
    entries: Vec<Entry>,
    prev_summary: Option<&str>,
    limit_tokens: u64,
) -> SummaryInput {
    let mut dropped = vec![false; entries.len()];
    let mut text = render_block(&entries, &dropped, prev_summary, 0);
    while estimate_tokens(&text) as u64 > limit_tokens {
        let Some(idx) = entries
            .iter()
            .enumerate()
            .position(|(idx, entry)| !entry.protected && !dropped[idx])
        else {
            // 只剩受保护消息，允许超限（至少保留首条 user）。
            break;
        };
        dropped[idx] = true;
        let dropped_count = dropped.iter().filter(|dropped| **dropped).count();
        text = render_block(&entries, &dropped, prev_summary, dropped_count);
    }

    let dropped_count = dropped.iter().filter(|dropped| **dropped).count();
    let estimated_tokens = u64::from(estimate_tokens(&text));
    SummaryInput {
        prev_summary: prev_summary.map(ToOwned::to_owned),
        messages_text: text,
        dropped_count,
        estimated_tokens,
    }
}

struct Entry {
    is_user: bool,
    protected: bool,
    line: String,
}

fn render_block(
    entries: &[Entry],
    dropped: &[bool],
    prev_summary: Option<&str>,
    dropped_count: usize,
) -> String {
    let mut out = String::new();
    if let Some(summary) = prev_summary {
        out.push_str(PREV_SUMMARY_HEADER);
        out.push('\n');
        out.push_str(summary);
        out.push('\n');
        out.push_str(RANGE_HEADER);
        out.push('\n');
    }

    let mut marker_written = false;
    for (entry, is_dropped) in entries.iter().zip(dropped) {
        if *is_dropped {
            if !marker_written {
                out.push('[');
                out.push_str(&dropped_count.to_string());
                out.push_str(" 条消息因体量省略]\n");
                marker_written = true;
            }
            continue;
        }
        out.push_str(&entry.line);
        out.push('\n');
    }
    out
}

fn message_content(msg: &Message) -> String {
    // 剪裁回写后正文是占位符；摘要读原文（P0-1 设计拍板：剪裁不损害摘要质量）。
    let content = msg.pruned_original.as_deref().unwrap_or(&msg.content);
    let max_chars = match msg.role {
        Role::Tool => TOOL_OUTPUT_MAX_CHARS,
        Role::Assistant => ASSISTANT_TEXT_MAX_CHARS,
        _ => return content.to_string(),
    };
    truncate_chars(content, max_chars)
}

/// 按字符（而非字节）截断，避免切坏 Unicode。
fn truncate_chars(content: &str, max_chars: usize) -> String {
    if content.chars().count() <= max_chars {
        return content.to_string();
    }
    let mut truncated: String = content.chars().take(max_chars).collect();
    truncated.push_str(TRUNCATED_SUFFIX);
    truncated
}

fn role_name(role: &Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}
