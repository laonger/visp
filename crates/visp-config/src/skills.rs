//! 内置技能定义与技能加载

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 单个内置技能的数据结构
pub struct BuiltinSkill {
    pub name: &'static str,
    pub description: &'static str,
    pub content: &'static str,
}

/// 返回所有内置技能
pub fn builtin_skills() -> &'static [BuiltinSkill] {
    // 无内建 skill：skill 体系完全由文件层掌控（项目 .visp/skills / 全局配置目录 skills / visp-game skills）。
    // 历史：曾内建 "delegation-workflow"（通用 AI 委托流程），但它在 VISP_CONFIG_DIR 重定向下仍恒存在，
    // 与 run_home 的游戏开发 skill 体系（technical-design/work-plan/building/testing）竞争且无法被同名覆盖，
    // 诱导主 agent 偏离游戏专属流程（f40 实测调用 4 次）。移除后 skill 单一来源为文件层。
    &[]
}

/// 按名称查找内置技能
pub fn find_builtin_skill(name: &str) -> Option<&'static BuiltinSkill> {
    builtin_skills().iter().find(|s| s.name == name)
}

/// 从 `.visp/skills/` 和全局 `~/.config/visp/skills/` 加载技能定义，格式化为 prompt 附加内容。
/// 每个技能目录下需有 `SKILL.md` 文件。
/// 项目级技能优先级高于全局级（同名时项目技能覆盖全局技能）。
pub fn load_skills(project_path: &Path) -> String {
    load_skills_inner(
        project_path,
        crate::path::skills_dir_global(),
        crate::path::skills_dir_visp_game(),
    )
}

/// 与 `load_skills` 相同，但允许指定全局技能目录（用于测试隔离）。
///
/// 全局技能目录默认由 `crate::path::skills_dir_global()` 解析，该函数基于
/// `global_config_dir()`，因此 `VISP_CONFIG_DIR`（`--config-dir` CLI 参数）
/// 会生效，而不是硬编码 `~/.config/visp`。
fn load_skills_inner(
    project_path: &Path,
    global_skills_dir: Option<PathBuf>,
    visp_game_skills_dir: Option<PathBuf>,
) -> String {
    let mut seen_names = HashSet::new();
    let mut sections = Vec::new();
    // 独占配置模式（daemon --config-dir）：跳过项目 .visp/skills 与 visp-game skills，
    // 只从独占目录（经 skills_dir_global 重定向）加载。
    let exclusive = crate::path::is_exclusive_config_mode();

    // 0. Built-in skills (lowest priority, can be overridden by file system)
    for skill in builtin_skills() {
        if !seen_names.insert(skill.name.to_string()) {
            continue;
        }
        let mut section = format!("### {}", skill.name);
        if !skill.description.is_empty() {
            section.push_str(&format!("\n{}", skill.description));
        }
        sections.push(section);
    }

    // 1. Project skills (higher priority)
    //    独占配置模式下跳过项目层。
    if !exclusive {
        let project_dir = crate::path::skills_dir_project(project_path);
        load_skills_from_dir(&project_dir, &mut seen_names, &mut sections, false);
    }

    // 2. Global skills (lower priority, skipped if project already has same name)
    //    路径来自 skills_dir_global()，遵循 VISP_CONFIG_DIR。
    if let Some(global_dir) = global_skills_dir {
        load_skills_from_dir(&global_dir, &mut seen_names, &mut sections, false);
    }

    // 3. visp-game skills (highest priority, overrides project and global on name clash)
    //    独占配置模式下跳过 visp-game 层。
    if !exclusive {
        if let Some(game_dir) = visp_game_skills_dir {
            load_skills_from_dir(&game_dir, &mut seen_names, &mut sections, true);
        }
    }

    if sections.is_empty() {
        return String::new();
    }

    format!(
        "\n\n## Available Skills\n\n\
         Use the `skill` tool to load a skill's detailed instructions.\n\n{}",
        sections.join("\n\n---\n\n")
    )
}

/// 从单个技能目录加载技能。
/// `seen_names` 跟踪已加载的技能名。
/// - `override_existing = false`（默认优先级语义）：同名跳过（先加载的优先）。
/// - `override_existing = true`（visp-game 最高优先级语义）：同名时移除旧条目，替换为新条目。
///
/// `sections` 追加加载到的技能格式化片段。
fn load_skills_from_dir(
    dir: &Path,
    seen_names: &mut HashSet<String>,
    sections: &mut Vec<String>,
    override_existing: bool,
) {
    if !dir.is_dir() {
        return;
    }

    let mut entries: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(|e| e.ok()).collect(),
        Err(_) => return,
    };
    entries.sort_by_key(|e| e.file_name());

    for entry in &entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_name = match path.file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => continue,
        };
        let section_prefix = format!("### {skill_name}\n");
        if override_existing {
            // 覆盖模式：移除所有已存在的同名条目（替换为 visp-game 版本）
            sections.retain(|s| !s.starts_with(&section_prefix));
        } else if !seen_names.insert(skill_name.clone()) {
            // 同名跳过（先前加载的优先）
            continue;
        }
        let skill_file = path.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        let content = match std::fs::read_to_string(&skill_file) {
            Ok(c) => c,
            Err(_) => continue,
        };
        // 提取 YAML frontmatter 中的 description（如果有）
        let description = extract_frontmatter_field(&content, "description");

        let mut section = format!("### {skill_name}");
        if let Some(desc) = description {
            section.push_str(&format!("\n{desc}"));
        }
        sections.push(section);
    }
}

/// 从 YAML frontmatter 中提取指定字段值
fn extract_frontmatter_field(content: &str, field: &str) -> Option<String> {
    let content = content.trim();
    if !content.starts_with("---") {
        return None;
    }
    let rest = content.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let frontmatter = &rest[..end];
    let prefix = format!("{field}:");
    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix(&prefix) {
            return Some(val.trim().to_string());
        }
    }
    None
}

/// 去除 YAML frontmatter，返回正文
pub fn strip_frontmatter(content: &str) -> &str {
    let content = content.trim();
    if !content.starts_with("---") {
        return content;
    }
    let rest = content.strip_prefix("---").unwrap();
    if let Some(end) = rest.find("\n---") {
        let after = &rest[end + 4..]; // skip \n + ---
        after.trim()
    } else {
        content
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    /// 测试用全局技能目录：`{home}/.config/visp/skills`
    /// （等价于 skills_dir_global() 在未设置 VISP_CONFIG_DIR 时的结果）
    fn home_global_skills_dir(home: &TempDir) -> PathBuf {
        home.path().join(".config").join("visp").join("skills")
    }

    #[test]
    fn test_builtin_skills_empty() {
        // 无内建 skill：skill 体系完全由文件层掌控（避免 builtin 与 run_home 游戏流程竞争）
        let skills = builtin_skills();
        assert!(skills.is_empty());
    }

    #[test]
    fn test_builtin_skills_have_name_and_content() {
        for skill in builtin_skills() {
            assert!(!skill.name.is_empty());
            assert!(!skill.content.is_empty());
        }
    }

    #[test]
    fn test_find_builtin_skill_none_after_removal() {
        // delegation-workflow 已从 builtin 移除（回归：曾内建并诱导主 agent 偏离游戏流程）
        assert!(find_builtin_skill("delegation-workflow").is_none());
    }

    #[test]
    fn test_find_builtin_skill_not_found() {
        assert!(find_builtin_skill("nonexistent-skill").is_none());
    }

    #[test]
    fn test_builtin_skill_no_delegation_workflow() {
        // 回归：builtin 中不存在任何诱导性委托流程 skill（delegation-workflow 已移除）
        assert!(
            builtin_skills()
                .iter()
                .all(|s| !s.content.contains("PREFERRED"))
        );
    }

    #[test]
    fn test_extract_frontmatter_field_found() {
        let content = "---\nname: test-skill\ndescription: A test skill\n---\n\nContent here";
        assert_eq!(
            extract_frontmatter_field(content, "description"),
            Some("A test skill".into())
        );
    }

    #[test]
    fn test_extract_frontmatter_field_missing() {
        let content = "---\nname: test\n---\n\nContent";
        assert_eq!(extract_frontmatter_field(content, "description"), None);
    }

    #[test]
    fn test_extract_frontmatter_field_no_frontmatter() {
        let content = "Just content";
        assert_eq!(extract_frontmatter_field(content, "name"), None);
    }

    #[test]
    fn test_strip_frontmatter_removes_yaml() {
        let content = "---\nname: test\n---\nBody text";
        assert_eq!(strip_frontmatter(content), "Body text");
    }

    #[test]
    fn test_strip_frontmatter_no_frontmatter() {
        let content = "Just body";
        assert_eq!(strip_frontmatter(content), "Just body");
    }

    #[test]
    #[serial]
    fn test_load_skills_empty_dir_no_builtins() {
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        // 无技能目录且无内建 skill → 无 "Available Skills" 段（builtin 已移除，skill 完全来自文件层）
        let orig_home = std::env::var("HOME").ok();
        unsafe { std::env::set_var("HOME", home.path()) };
        let result = load_skills(tmp.path());
        if let Some(h) = orig_home {
            unsafe { std::env::set_var("HOME", h) };
        } else {
            unsafe { std::env::remove_var("HOME") };
        }
        assert!(!result.contains("delegation-workflow"));
        assert!(!result.contains("Available Skills"));
    }

    #[test]
    #[serial]
    fn test_load_skills_with_skill_file() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".visp").join("skills").join("my-skill");
        std::fs::create_dir_all(&skills_dir).unwrap();
        let mut f = std::fs::File::create(skills_dir.join("SKILL.md")).unwrap();
        f.write_all(
            b"---\nname: my-skill\ndescription: A custom skill\n---\n\nDo something useful.\n",
        )
        .unwrap();

        let result = load_skills_inner(tmp.path(), Some(home_global_skills_dir(&home)), None);
        assert!(result.contains("my-skill"));
        assert!(result.contains("A custom skill"));
        assert!(!result.contains("Do something useful.")); // body 不应包含在提示词中
        assert!(result.contains("Available Skills"));
    }

    #[test]
    #[serial]
    fn test_load_skills_ignores_non_skill_dirs() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let skills_dir = tmp.path().join(".visp").join("skills").join("my-skill");
        std::fs::create_dir_all(&skills_dir).unwrap();
        let mut f = std::fs::File::create(skills_dir.join("SKILL.md")).unwrap();
        f.write_all(b"---\nname: my-skill\n---\n\nContent").unwrap();
        // Add a non-skill file/dir
        std::fs::create_dir_all(tmp.path().join(".visp").join("skills").join("not-a-skill"))
            .unwrap();

        let result = load_skills_inner(tmp.path(), Some(home_global_skills_dir(&home)), None);
        assert!(result.contains("my-skill"));
    }

    #[test]
    #[serial]
    fn test_load_skills_global_skills_loaded() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();

        // Create global skill at ~/.config/visp/skills/global-tool/
        let global_skill_dir = home
            .path()
            .join(".config")
            .join("visp")
            .join("skills")
            .join("global-tool");
        std::fs::create_dir_all(&global_skill_dir).unwrap();
        let mut f = std::fs::File::create(global_skill_dir.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: A global skill\n---\n\nDo stuff.\n")
            .unwrap();

        let result = load_skills_inner(tmp.path(), Some(home_global_skills_dir(&home)), None);
        assert!(
            result.contains("global-tool"),
            "should contain global skill"
        );
        assert!(
            result.contains("A global skill"),
            "should contain global skill description"
        );
        assert!(result.contains("Available Skills"));
    }

    #[test]
    #[serial]
    fn test_load_skills_project_overrides_global() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();

        // Create project skill
        let project_skill = tmp.path().join(".visp").join("skills").join("my-tool");
        std::fs::create_dir_all(&project_skill).unwrap();
        let mut f = std::fs::File::create(project_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Project version\n---\n\nProject content.\n")
            .unwrap();

        // Create global skill with same name (should be overridden)
        let global_skill = home
            .path()
            .join(".config")
            .join("visp")
            .join("skills")
            .join("my-tool");
        std::fs::create_dir_all(&global_skill).unwrap();
        let mut f = std::fs::File::create(global_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Global version\n---\n\nGlobal content.\n")
            .unwrap();

        let result = load_skills_inner(tmp.path(), Some(home_global_skills_dir(&home)), None);
        assert!(
            result.contains("Project version"),
            "should use project version description"
        );
        assert!(
            !result.contains("Global version"),
            "should NOT contain global version description"
        );
        assert!(result.contains("my-tool"), "should contain the skill name");
    }

    #[test]
    #[serial]
    fn test_load_skills_both_project_and_global() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();

        // Create project skill (unique name)
        let project_skill = tmp.path().join(".visp").join("skills").join("proj-skill");
        std::fs::create_dir_all(&project_skill).unwrap();
        let mut f = std::fs::File::create(project_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Project only\n---\n\nContent.\n")
            .unwrap();

        // Create global skill (unique name)
        let global_skill = home
            .path()
            .join(".config")
            .join("visp")
            .join("skills")
            .join("glob-skill");
        std::fs::create_dir_all(&global_skill).unwrap();
        let mut f = std::fs::File::create(global_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Global only\n---\n\nContent.\n")
            .unwrap();

        let result = load_skills_inner(tmp.path(), Some(home_global_skills_dir(&home)), None);
        assert!(
            result.contains("proj-skill"),
            "should contain project skill"
        );
        assert!(result.contains("glob-skill"), "should contain global skill");
        assert!(result.contains("Project only"));
        assert!(result.contains("Global only"));
    }

    /// 回归：全局技能目录必须遵循 VISP_CONFIG_DIR（--config-dir），
    /// 而不是硬编码 `~/.config/visp`。
    #[test]
    #[serial]
    fn test_load_skills_respects_visp_config_dir() {
        use std::io::Write;
        let project = TempDir::new().unwrap();
        let config = TempDir::new().unwrap();
        let skill_dir = config.path().join("skills").join("cfg-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        let mut f = std::fs::File::create(skill_dir.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: From config dir\n---\n\nBody.\n")
            .unwrap();

        let orig = std::env::var("VISP_CONFIG_DIR").ok();
        unsafe { std::env::set_var("VISP_CONFIG_DIR", config.path()) };
        let result = load_skills(project.path());
        match orig {
            Some(v) => unsafe { std::env::set_var("VISP_CONFIG_DIR", v) },
            None => unsafe { std::env::remove_var("VISP_CONFIG_DIR") },
        }

        assert!(
            result.contains("cfg-skill"),
            "global skills must honor VISP_CONFIG_DIR, got: {result}"
        );
        assert!(result.contains("From config dir"));
    }

    #[test]
    #[serial]
    fn test_load_skills_visp_game_overrides_project_and_global() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();

        // Create project skill
        let project_skill = tmp.path().join(".visp").join("skills").join("my-tool");
        std::fs::create_dir_all(&project_skill).unwrap();
        let mut f = std::fs::File::create(project_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Project version\n---\n\nProject content.\n")
            .unwrap();

        // Create global skill with same name
        let global_skill = home
            .path()
            .join(".config")
            .join("visp")
            .join("skills")
            .join("my-tool");
        std::fs::create_dir_all(&global_skill).unwrap();
        let mut f = std::fs::File::create(global_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Global version\n---\n\nGlobal content.\n")
            .unwrap();

        // Create visp-game skill with same name (highest priority)
        let game_skill = home
            .path()
            .join(".config")
            .join("visp-game")
            .join("skills")
            .join("my-tool");
        std::fs::create_dir_all(&game_skill).unwrap();
        let mut f = std::fs::File::create(game_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Game version\n---\n\nGame content.\n")
            .unwrap();

        let result = load_skills_inner(
            tmp.path(),
            Some(home_global_skills_dir(&home)),
            Some(
                home.path()
                    .join(".config")
                    .join("visp-game")
                    .join("skills"),
            ),
        );
        assert!(
            result.contains("Game version"),
            "should use visp-game version description"
        );
        assert!(
            !result.contains("Project version"),
            "should NOT contain project version description"
        );
        assert!(
            !result.contains("Global version"),
            "should NOT contain global version description"
        );
        assert!(result.contains("my-tool"), "should contain the skill name");
    }


    #[test]
    #[serial]
    fn test_load_skills_visp_game_adds_new_skill() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();

        // visp-game skill with unique name
        let game_skill = home
            .path()
            .join(".config")
            .join("visp-game")
            .join("skills")
            .join("game-only-skill");
        std::fs::create_dir_all(&game_skill).unwrap();
        let mut f = std::fs::File::create(game_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Game only\n---\n\nContent.\n")
            .unwrap();

        let result = load_skills_inner(
            tmp.path(),
            Some(home_global_skills_dir(&home)),
            Some(
                home.path()
                    .join(".config")
                    .join("visp-game")
                    .join("skills"),
            ),
        );
        assert!(
            result.contains("game-only-skill"),
            "should contain visp-game skill"
        );
        assert!(result.contains("Game only"));
    }

    #[test]
    #[serial]
    fn test_exclusive_mode_only_loads_exclusive_dir_skills() {
        use std::io::Write;
        let tmp = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let exclusive_dir = TempDir::new().unwrap();

        // 干扰源 1：项目 .visp/skills（应被忽略）
        let project_skill = tmp
            .path()
            .join(".visp")
            .join("skills")
            .join("project-skill");
        std::fs::create_dir_all(&project_skill).unwrap();
        let mut f = std::fs::File::create(project_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Project skill\n---\n\nProject content.\n")
            .unwrap();

        // 干扰源 2：visp-game skills（应被忽略）
        let game_skill = home
            .path()
            .join(".config")
            .join("visp-game")
            .join("skills")
            .join("game-skill");
        std::fs::create_dir_all(&game_skill).unwrap();
        let mut f = std::fs::File::create(game_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Game skill\n---\n\nGame content.\n")
            .unwrap();

        // 独占目录 skills（唯一应加载的内容）
        let exclusive_skill = exclusive_dir
            .path()
            .join("skills")
            .join("exclusive-skill");
        std::fs::create_dir_all(&exclusive_skill).unwrap();
        let mut f = std::fs::File::create(exclusive_skill.join("SKILL.md")).unwrap();
        f.write_all(b"---\ndescription: Exclusive skill\n---\n\nExclusive content.\n")
            .unwrap();

        crate::path::set_exclusive_config_dir(Some(exclusive_dir.path().to_path_buf()));
        let result = load_skills_inner(
            tmp.path(),
            Some(exclusive_dir.path().join("skills")),
            Some(home.path().join(".config").join("visp-game").join("skills")),
        );
        crate::path::set_exclusive_config_dir(None);

        assert!(result.contains("exclusive-skill"));
        assert!(result.contains("Exclusive skill"));
        assert!(!result.contains("project-skill"));
        assert!(!result.contains("game-skill"));
    }
}
