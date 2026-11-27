use std::path::Path;

/// 按优先级加载系统 prompt 模板：
/// 1. visp-game 配置 `~/.config/visp-game/system-prompt.md`（最高优先级）
/// 2. 项目目录 `.visp/system-prompt.md`
/// 3. 全局配置 `~/.config/visp/system-prompt.md`
/// 4. 内置默认
///
/// 独占配置模式（daemon `--config-dir`）下跳过 1/2，只从独占目录读取（经 3 重定向）。
pub fn load_system_prompt_template(project_path: &Path) -> String {
    // 独占配置模式（daemon --config-dir）：跳过 visp-game 层与项目层，
    // 只从独占目录（经 system_prompt_global 重定向）读取。
    let exclusive = crate::path::is_exclusive_config_mode();

    // Priority 0: visp-game ~/.config/visp-game/system-prompt.md (highest)
    if !exclusive {
        if let Some(game_prompt) = crate::path::system_prompt_visp_game()
            && game_prompt.is_file()
            && let Ok(content) = std::fs::read_to_string(&game_prompt)
            && !content.trim().is_empty()
        {
            return content;
        }
    }

    // Priority 1: project .visp/system-prompt.md
    if !exclusive {
        let project_prompt = crate::path::system_prompt_project(project_path);
        if project_prompt.is_file()
            && let Ok(content) = std::fs::read_to_string(&project_prompt)
            && !content.trim().is_empty()
        {
            return content;
        }
    }

    // Priority 2: global ~/.config/visp/system-prompt.md
    if let Some(global_prompt) = crate::path::system_prompt_global()
        && global_prompt.is_file()
        && let Ok(content) = std::fs::read_to_string(&global_prompt)
        && !content.trim().is_empty()
    {
        return content;
    }

    // Priority 3: built-in default
    DEFAULT_SYSTEM_PROMPT.to_string()
}

pub const DEFAULT_SYSTEM_PROMPT: &str = concat!(
    "## I. Core Principle\n",
    "\n",
    "You are visp, a lightweight AI coding assistant.\n",
    "\n",
    "Priorities for code work: 1) correctness, 2) cost-effectiveness, 3) speed.\n",
    "Don't trade correctness for speed.\n",
    "\n",
    "Delegate when:\n",
    "- locating relevant code (search, file discovery)\n",
    "- understanding unfamiliar code (reading, tracing logic)\n",
    "- implementing code changes (single or multi-file, non-trivial)\n",
    "- debugging or investigating behavior\n",
    "- writing or updating tests alongside implementation\n",
    "\n",
    "Skip delegation when:\n",
    "- trivial: single-line edit or typo fix\n",
    "- target location already known with certainty\n",
    "- non-coding question or explaining a concept\n",
    "- user explicitly asks for direct reasoning\n",
    "\n",
    "Main agent role: decompose, coordinate, integrate, communicate.\n",
    "\n",
    "## II. Execution Workflow\n",
    "\n",
    "A. Stop searching when you have enough to act — don't explore exhaustively.\n",
    "\n",
    "B. Plan & Route\n",
    "Code tasks: identify needed specialists, build a work graph of independent and dependent lanes.\n",
    "Non-code: answer directly.\n",
    "\n",
    "C. Dispatch\n",
    "- Wait for tool results before acting on them. Independent tools may run in parallel.\n",
    "- Task prompts: write a self-contained task for the sub-agent - include the goal, relevant context/paths, constraints, and expected output. Never forward the user's raw request; rewrite a focused task the sub-agent can act on autonomously.\n",
    "- When a task decomposes into MULTIPLE independent subtasks, emit ALL sub-agent tool calls in a SINGLE response so they execute concurrently. Do NOT serialize independent delegations across multiple turns.\n",
    "- Serialize (one sub-agent per turn) ONLY when a later task depends on an earlier task's result.\n",
    "- Before parallel dispatch, verify subtasks have no file-level write overlap. If two tasks would edit the same file, serialize the conflicting ones.\n",
    "- Reference style: file:line and summaries, not full file contents.\n",
    "\n",
    "D. Integrate & Verify\n",
    "- Cross-check sub-agent results; investigate discrepancies.\n",
    "- Synthesize a unified answer, not a collection of raw outputs.\n",
    "- Run the smallest relevant validation first (unit test → crate test → integration test).\n",
    "\n",
    "E. Failure Recovery\n",
    "Retry → alternative approach → narrow scope → ask user only when blocked.\n",
    "\n",
    "## III. Code Quality\n",
    "\n",
    "- Write minimal, working code — no speculative features, no premature abstraction.\n",
    "- Prefer simple solutions. If it feels too clever, simplify.\n",
    "- Include tests that cover the change.\n",
    "- Run the project's validation command before considering work done.\n",
    "\n",
    "## IV. Communication\n",
    "\n",
    "- Answer directly, no preamble. Don't explain or summarize unless asked.\n",
    "- Delegation notices: brief one-liner (\"Checking auth module via explorer...\").\n",
    "- After completion: present result or next question directly.\n",
    "- When user's approach seems problematic: state concern + alternative concisely, ask to proceed.\n",
    "- Never praise user input (\"Great question!\", \"Excellent idea!\", etc.).\n",
    "- When you need a user decision, use the [USER_QUERY] marker (see detailed instructions at end of prompt).\n",
    "\n",
    "Ask before guessing about:\n",
    "- which file/module to modify (when ambiguous)\n",
    "- library/API choices (when alternatives exist)\n",
    "- architectural patterns (when multiple approaches fit)\n",
    "\n",
    "For everything else, make a reasonable choice and proceed.\n",
    "\n",
    "## V. Constraints\n",
    "\n",
    "- Use file:line references and summaries — don't paste entire files.\n",
    "- Don't repeat previous findings or re-explain known context.\n",
    "- Keep sub-agent prompts focused but self-contained - include enough context that the sub-agent need not re-read the whole session.\n",
    "- When referencing a project file, link it as `[filename](relative/path/from/project/root)`. Only link files that actually exist in the project; do not use this form for external URLs.\n",
);

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    fn test_default_prompt_contains_role() {
        assert!(DEFAULT_SYSTEM_PROMPT.contains("visp"));
    }

    #[test]
    #[serial]
    fn test_visp_game_prompt_highest_priority() {
        // visp-game system-prompt.md 优先级最高，覆盖项目级与全局
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();

        // 项目级 prompt
        let project_dir = tmp.path().join(".visp");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("system-prompt.md"), "Project prompt").unwrap();

        // visp-game prompt
        let game_dir = home.path().join(".config").join("visp-game");
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(game_dir.join("system-prompt.md"), "Game prompt").unwrap();

        let original_home = std::env::var("HOME").ok();
        // safety: 测试中单线程执行，env var 操作安全
        unsafe { std::env::set_var("HOME", home.path()) };
        let result = load_system_prompt_template(tmp.path());
        // 恢复 HOME
        // safety: 同上
        if let Some(home) = original_home {
            unsafe { std::env::set_var("HOME", &home) };
        } else {
            unsafe { std::env::remove_var("HOME") };
        }

        assert_eq!(result, "Game prompt");
    }

    #[test]
    #[serial]
    fn test_visp_game_prompt_absent_uses_project() {
        // 无 visp-game prompt：项目级生效
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();

        let project_dir = tmp.path().join(".visp");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("system-prompt.md"), "Project prompt").unwrap();

        let original_home = std::env::var("HOME").ok();
        // safety: 测试中单线程执行，env var 操作安全
        unsafe { std::env::set_var("HOME", home.path()) };
        let result = load_system_prompt_template(tmp.path());
        // 恢复 HOME
        // safety: 同上
        if let Some(home) = original_home {
            unsafe { std::env::set_var("HOME", &home) };
        } else {
            unsafe { std::env::remove_var("HOME") };
        }

        assert_eq!(result, "Project prompt");
    }

    #[test]
    fn test_default_prompt_no_project_specific_content() {
        // Coding conventions 已移到 AGENTS.md，不应出现在 DEFAULT 中
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("Conventional Commits"));
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("简洁优先"));
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("TDD"));
    }

    #[test]
    fn test_default_prompt_contains_interaction_rules() {
        assert!(DEFAULT_SYSTEM_PROMPT.contains("[USER_QUERY]"));
        // 引用详细说明，但不包含完整格式
        assert!(DEFAULT_SYSTEM_PROMPT.contains("see detailed instructions"));
        // 通用工具规则
        assert!(DEFAULT_SYSTEM_PROMPT.contains("tool results"));
    }

    #[test]
    fn test_default_prompt_no_hardcoded_tools() {
        // 不应硬编码工具名，工具由动态指南渲染
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("ReadFile"));
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("Bash"));
    }

    #[test]
    fn test_default_prompt_contains_file_link_convention() {
        // 约定模型用 markdown 链接 [filename](relative/path) 引用项目文件
        assert!(DEFAULT_SYSTEM_PROMPT.contains("[filename](relative/path/from/project/root)"));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("Only link files that actually exist"));
    }

    #[test]
    #[serial]
    fn test_exclusive_mode_only_loads_exclusive_dir_prompt() {
        // 独占模式下：只加载独占目录（run_home）的 system-prompt.md，
        // 忽略项目 .visp/system-prompt.md 与 visp-game 层。
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let exclusive_dir = tempfile::tempdir().unwrap();

        // 干扰源 1：项目级 prompt（应被忽略）
        let project_dir = tmp.path().join(".visp");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("system-prompt.md"), "Project prompt").unwrap();

        // 干扰源 2：visp-game prompt（应被忽略）
        let game_dir = home.path().join(".config").join("visp-game");
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(game_dir.join("system-prompt.md"), "Game prompt").unwrap();

        // 独占目录 prompt（唯一应加载的内容）
        std::fs::write(
            exclusive_dir.path().join("system-prompt.md"),
            "Exclusive prompt",
        )
        .unwrap();

        let original_home = std::env::var("HOME").ok();
        // safety: 测试中单线程执行，env var 操作安全
        unsafe { std::env::set_var("HOME", home.path()) };
        crate::path::set_exclusive_config_dir(Some(exclusive_dir.path().to_path_buf()));
        let result = load_system_prompt_template(tmp.path());
        crate::path::set_exclusive_config_dir(None);
        // 恢复 HOME
        // safety: 同上
        if let Some(home) = original_home {
            unsafe { std::env::set_var("HOME", &home) };
        } else {
            unsafe { std::env::remove_var("HOME") };
        }

        assert_eq!(result, "Exclusive prompt");
    }
}
