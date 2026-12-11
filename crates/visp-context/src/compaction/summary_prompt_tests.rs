//! `render_summary_prompt` 测试。

use super::*;

const SYSTEM_TEMPLATE: &str = "你是对话压缩器，请用 {language} 输出。";
const USER_TEMPLATE: &str = "目标长度: {target_tokens}\n\
                             旧摘要: {prev_summary}\n\
                             对话:\n{messages}";

fn input(prev_summary: Option<&str>, messages_text: &str) -> SummaryInput {
    SummaryInput {
        prev_summary: prev_summary.map(ToOwned::to_owned),
        messages_text: messages_text.to_string(),
        dropped_count: 0,
        estimated_tokens: 10,
    }
}

#[test]
fn renders_all_placeholders() {
    let input = input(Some("OLD-SUMMARY"), "[0] user: hello\n[1] assistant: hi\n");
    let prompt =
        render_summary_prompt(SYSTEM_TEMPLATE, USER_TEMPLATE, &input, "zh", 512).expect("模板合法");

    assert_eq!(prompt.system, "你是对话压缩器，请用 zh 输出。");
    assert!(prompt.user.contains("目标长度: 512"));
    assert!(prompt.user.contains("旧摘要: OLD-SUMMARY"));
    assert!(prompt.user.contains("[0] user: hello"));
    assert!(!prompt.system.contains('{'));
    assert!(!prompt.user.contains('{'));
    assert!(!prompt.user.contains("[truncated]"));
}

#[test]
fn empty_prev_summary() {
    let input = input(None, "[0] user: hello\n");
    let prompt =
        render_summary_prompt(SYSTEM_TEMPLATE, USER_TEMPLATE, &input, "en", 100).expect("模板合法");

    assert!(!prompt.user.contains("{prev_summary}"), "占位符不应残留");
    assert!(!prompt.user.contains("OLD-SUMMARY"));
    assert!(prompt.user.contains("旧摘要: \n"));
}

#[test]
fn missing_placeholder_errors() {
    let input = input(None, "[0] user: hello\n");
    let result = render_summary_prompt(
        SYSTEM_TEMPLATE,
        "目标长度: {target_tokens}\n旧摘要: {prev_summary}",
        &input,
        "zh",
        100,
    );

    assert_eq!(result, Err(CompactionError::MissingPlaceholder("messages")));
    assert!(result.unwrap_err().to_string().contains("{messages}"));
}

#[test]
fn unicode_content_preserved() {
    let input = input(Some("旧摘要：已完成😀"), "[0] user: 你好，世界 🌍\n");
    let prompt = render_summary_prompt(SYSTEM_TEMPLATE, USER_TEMPLATE, &input, "中文", 256)
        .expect("模板合法");

    assert!(prompt.user.contains("旧摘要：已完成😀"));
    assert!(prompt.user.contains("你好，世界 🌍"));
    assert!(prompt.system.contains("中文"));
}
