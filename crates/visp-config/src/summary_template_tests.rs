use crate::summary_template::{DEFAULT_SUMMARY_TEMPLATE, REQUIRED_PLACEHOLDERS, SummaryTemplate};
use std::io::Write;

#[test]
fn messages_placeholder_must_be_in_user_section() {
    // {messages} 只在 system 段：加载期报错并回退内置（与渲染器口径一致，P1-11）。
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "=== system ===\nSummarize {{messages}} only.\n\n\
         === user ===\nprev: {{prev_summary}}\n\
         budget: {{target_tokens}}\n\
         lang: {{language}}\n"
    )
    .unwrap();

    let (template, warnings) = SummaryTemplate::load(Some(file.path()));
    assert_eq!(template, SummaryTemplate::builtin());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("user 段"),
        "warning 应说明 {{messages}} 必须在 user 段：{}",
        warnings[0]
    );
}

#[test]
fn valid_template_loads_unchanged() {
    // 四个占位符都在 user 段：加载成功、无 warning（P1-11 不得误伤合法模板）。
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
    assert!(warnings.is_empty(), "合法模板不应产生 warning");
    assert!(template.user.contains("{messages}"));
    assert_eq!(template.version_tag().len(), 8);
}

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

// ── P1-18：模板路径按项目根解析 ──────────────────────────────────────────

fn write_template(root: &std::path::Path, relative: &str, marker: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(
            "=== system ===\n{marker}\n\n\
             === user ===\n{{prev_summary}}\n{{messages}}\n\
             {{target_tokens}}\n{{language}}\n"
        ),
    )
    .unwrap();
}

#[test]
fn template_resolved_from_project_root() {
    let project_root = tempfile::TempDir::new().unwrap();
    write_template(
        project_root.path(),
        "config/summary.md",
        "PROJECT-ROOT-MARKER",
    );

    // 相对路径以项目根为基准拼接，与进程当前目录无关。
    let resolved = crate::summary_template::resolve_summary_template_path(
        project_root.path(),
        Some("config/summary.md"),
    );
    assert_eq!(
        resolved.as_deref(),
        Some(project_root.path().join("config/summary.md").as_path())
    );

    let (template, warnings) = crate::summary_template::load_summary_template(
        project_root.path(),
        Some("config/summary.md"),
    );
    assert!(
        warnings.is_empty(),
        "合法模板不应产生 warning: {warnings:?}"
    );
    assert!(
        template.system.contains("PROJECT-ROOT-MARKER"),
        "应读到项目根下的自定义模板，而非内置模板"
    );

    // 绝对路径原样使用；未配置时走内置模板。
    let absolute = project_root.path().join("config/summary.md");
    assert_eq!(
        crate::summary_template::resolve_summary_template_path(
            project_root.path(),
            Some(absolute.to_str().unwrap()),
        )
        .as_deref(),
        Some(absolute.as_path())
    );
    assert!(
        crate::summary_template::resolve_summary_template_path(project_root.path(), None).is_none()
    );
}

// ── P2-22：模板按会话缓存 ────────────────────────────────────────────────

#[test]
fn template_cached_per_session() {
    use crate::summary_template::SummaryTemplateCache;

    let project_root = tempfile::TempDir::new().unwrap();
    write_template(project_root.path(), "summary.md", "VERSION-ONE");
    let cache = SummaryTemplateCache::new();

    let (first, warnings) = cache.get_or_load("sess-1", project_root.path(), Some("summary.md"));
    assert!(warnings.is_empty());
    assert!(first.system.contains("VERSION-ONE"));

    // 会话内改文件不生效：第二次命中缓存，不重新读盘。
    write_template(project_root.path(), "summary.md", "VERSION-TWO");
    let (second, warnings) = cache.get_or_load("sess-1", project_root.path(), Some("summary.md"));
    assert!(warnings.is_empty(), "命中缓存不应重复返回 warning");
    assert!(
        second.system.contains("VERSION-ONE"),
        "同一会话应复用首次加载的模板"
    );

    // 另一个会话独立加载：不是进程级单份缓存。
    let (other, _) = cache.get_or_load("sess-2", project_root.path(), Some("summary.md"));
    assert!(other.system.contains("VERSION-TWO"));
}

#[test]
fn template_reloaded_when_session_restarts() {
    use crate::summary_template::SummaryTemplateCache;

    let project_root = tempfile::TempDir::new().unwrap();
    write_template(project_root.path(), "summary.md", "VERSION-ONE");

    let first_cache = SummaryTemplateCache::new();
    let (first, _) = first_cache.get_or_load("sess-1", project_root.path(), Some("summary.md"));
    assert!(first.system.contains("VERSION-ONE"));

    // 重开会话 = 新缓存实例（daemon 重启 / 会话生命周期结束）：重新读盘。
    write_template(project_root.path(), "summary.md", "VERSION-TWO");
    let restarted = SummaryTemplateCache::new();
    let (reloaded, _) = restarted.get_or_load("sess-1", project_root.path(), Some("summary.md"));
    assert!(
        reloaded.system.contains("VERSION-TWO"),
        "会话重启后应重新加载当前模板"
    );
}

#[test]
fn broken_template_warns_once() {
    use crate::summary_template::SummaryTemplateCache;

    let project_root = tempfile::TempDir::new().unwrap();
    std::fs::write(
        project_root.path().join("broken.md"),
        "not a valid template",
    )
    .unwrap();

    let cache = SummaryTemplateCache::new();
    let (first, warnings) = cache.get_or_load("sess-1", project_root.path(), Some("broken.md"));
    assert_eq!(*first, SummaryTemplate::builtin(), "损坏模板应回退内置");
    assert_eq!(warnings.len(), 1, "首次加载应报告一次 fallback warning");

    let (_, warnings) = cache.get_or_load("sess-1", project_root.path(), Some("broken.md"));
    assert!(warnings.is_empty(), "同一会话后续回合不得重复告警");
}
