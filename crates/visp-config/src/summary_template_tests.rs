use crate::summary_template::{DEFAULT_SUMMARY_TEMPLATE, REQUIRED_PLACEHOLDERS, SummaryTemplate};
use std::io::Write;

#[test]
fn builtin_has_all_placeholders() {
    let template = SummaryTemplate::builtin();

    for placeholder in REQUIRED_PLACEHOLDERS {
        assert!(
            DEFAULT_SUMMARY_TEMPLATE.contains(placeholder),
            "内置模板缺少占位符 {placeholder}"
        );
        assert!(
            template.user.contains(placeholder),
            "内置模板 user 段缺少占位符 {placeholder}"
        );
    }
    assert_eq!(template.version_tag(), "v1");
    assert!(!template.system.trim().is_empty(), "system 段不应为空");
}

#[test]
fn loads_override_file() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "=== system ===\nOnly summarize.\n\n\
         === user ===\nprev: {{prev_summary}}\n\
         msgs: {{messages}}\n\
         budget: {{target_tokens}}\n\
         lang: {{language}}\n"
    )
    .unwrap();

    let (template, warnings) = SummaryTemplate::load(Some(file.path()));
    assert!(warnings.is_empty(), "合法覆盖文件不应产生 warning");
    assert_eq!(template.system, "Only summarize.");
    assert!(template.user.contains("msgs: {messages}"));

    let tag = template.version_tag();
    assert_eq!(tag.len(), 8, "版本标签应为 8 位十六进制：{tag}");
    assert!(
        tag.chars().all(|c| c.is_ascii_hexdigit()),
        "版本标签应为十六进制：{tag}"
    );
    assert_ne!(tag, "v1", "覆盖文件应使用内容哈希作为版本标签");
}

#[test]
fn missing_file_falls_back() {
    let dir = tempfile::TempDir::new().unwrap();
    let missing = dir.path().join("does-not-exist.md");

    let (template, warnings) = SummaryTemplate::load(Some(&missing));
    assert_eq!(template, SummaryTemplate::builtin());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("falling back"),
        "warning 应说明回退：{}",
        warnings[0]
    );
}

#[test]
fn broken_placeholder_falls_back() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "=== system ===\nOnly summarize.\n\n\
         === user ===\n{{prev_summary}}\n\
         {{target_tokens}}\n\
         {{language}}\n"
    )
    .unwrap();

    let (template, warnings) = SummaryTemplate::load(Some(file.path()));
    assert_eq!(template, SummaryTemplate::builtin());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("{messages}"),
        "warning 应点名缺失占位符：{}",
        warnings[0]
    );
}

#[test]
fn no_path_uses_builtin() {
    let (template, warnings) = SummaryTemplate::load(None);
    assert_eq!(template, SummaryTemplate::builtin());
    assert!(warnings.is_empty());
}
