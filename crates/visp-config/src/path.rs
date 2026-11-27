use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

/// 独占配置模式下的配置目录（由 daemon `--config-dir` 设置）。
/// `Some(dir)` 表示独占模式：所有全局配置只从该目录读取，
/// 忽略项目 `.visp/`、visp-game 层与环境变量覆盖。
/// `None` 表示未启用独占模式（默认行为）。
///
/// 用 `OnceLock<RwLock<Option<PathBuf>>>` 而非直接 `OnceLock<PathBuf>`，
/// 是为了让测试可以 `set_exclusive_config_dir(None)` 复位。
static EXCLUSIVE_CONFIG_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn exclusive_config_dir_lock() -> &'static RwLock<Option<PathBuf>> {
    EXCLUSIVE_CONFIG_DIR.get_or_init(|| RwLock::new(None))
}

/// 设置独占配置目录：`Some(dir)` 进入独占模式，`None` 退出（测试复位用）。
///
/// 独占模式下 `global_config_dir()` 直接返回该目录（优先于 `VISP_CONFIG_DIR`
/// 环境变量），且各加载函数跳过项目 `.visp/`、visp-game 层与环境变量覆盖。
pub fn set_exclusive_config_dir(dir: Option<PathBuf>) {
    *exclusive_config_dir_lock().write().unwrap() = dir;
}

/// 返回当前独占配置目录（克隆），未启用独占模式时返回 `None`。
pub fn exclusive_config_dir() -> Option<PathBuf> {
    exclusive_config_dir_lock().read().unwrap().clone()
}

/// 是否处于独占配置模式（daemon 以 `--config-dir` 启动）。
pub fn is_exclusive_config_mode() -> bool {
    exclusive_config_dir().is_some()
}

/// 返回用户的 home 目录路径
pub fn home_dir() -> Option<PathBuf> {
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home);
    }

    #[cfg(windows)]
    {
        if let Some(home) = non_empty_env_path("USERPROFILE") {
            return Some(home);
        }
        if let (Some(drive), Some(path)) = (
            non_empty_env_path("HOMEDRIVE"),
            non_empty_env_path("HOMEPATH"),
        ) {
            return Some(drive.join(path));
        }
    }

    None
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name).filter(|value| !value.is_empty())?;

    #[cfg(windows)]
    {
        return Some(normalize_windows_env_path(value));
    }

    #[cfg(not(windows))]
    Some(PathBuf::from(value))
}

#[cfg(windows)]
fn normalize_windows_env_path(value: std::ffi::OsString) -> PathBuf {
    let text = value.to_string_lossy();
    let bytes = text.as_bytes();

    // Git Bash/MSYS commonly exports paths such as `/c/Users/name`.
    // Convert those to native drive paths before passing them to Win32 APIs.
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let drive = bytes[1] as char;
        let rest = text[3..].replace('/', "\\");
        return PathBuf::from(format!("{drive}:\\{rest}"));
    }

    PathBuf::from(value)
}

/// 返回当前工作目录
pub fn project_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// 返回 `{project}/.visp` 目录
pub fn visp_dir(project: &Path) -> PathBuf {
    project.join(".visp")
}

/// 全局配置目录根。
///
/// 优先级：
/// 1. 独占配置目录（daemon `--config-dir` 指定，独占模式下忽略所有其他来源）
/// 2. 环境变量 `VISP_CONFIG_DIR`（可由 `--config-dir` CLI 参数设置）
/// 3. `~/.config/visp`（默认）
///
/// 所有 `*_global()` 路径函数都基于此，因此设置独占配置目录
/// 即可重定向 daemon.toml / rules / skills / agents / AGENTS.md 等全部全局配置。
pub fn global_config_dir() -> Option<PathBuf> {
    // 独占配置模式：直接返回独占目录（优先于 VISP_CONFIG_DIR 环境变量）
    if let Some(dir) = exclusive_config_dir() {
        return Some(dir);
    }

    if let Some(dir) = non_empty_env_path("VISP_CONFIG_DIR") {
        return Some(dir);
    }

    // Preserve an explicitly supplied HOME (used by Git Bash and tests).
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home.join(".config").join("visp"));
    }

    #[cfg(windows)]
    if let Some(app_data) = non_empty_env_path("APPDATA") {
        return Some(app_data.join("visp"));
    }

    home_dir().map(|h| h.join(".config").join("visp"))
}

/// 全局数据目录根（logs 等）。
///
/// 优先级：
/// 1. 环境变量 `VISP_DATA_DIR`
/// 2. `~/.visp`（默认）
pub fn global_data_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty_env_path("VISP_DATA_DIR") {
        return Some(dir);
    }

    // Preserve an explicitly supplied HOME (used by Git Bash and tests).
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home.join(".visp"));
    }

    #[cfg(windows)]
    if let Some(local_app_data) = non_empty_env_path("LOCALAPPDATA") {
        return Some(local_app_data.join("visp"));
    }

    home_dir().map(|h| h.join(".visp"))
}

/// 返回 `{project}/.visp/daemon.toml`
pub fn daemon_toml_project(project: &Path) -> PathBuf {
    visp_dir(project).join("daemon.toml")
}

/// 返回 `~/.config/visp/daemon.toml`
pub fn daemon_toml_global() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("daemon.toml"))
}

/// 返回 `{project}/.visp/rules`
pub fn rules_dir_project(project: &Path) -> PathBuf {
    visp_dir(project).join("rules")
}

/// 返回 `~/.config/visp/rules`
pub fn rules_dir_global() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("rules"))
}

/// 返回 `{project}/.visp/skills`
pub fn skills_dir_project(project: &Path) -> PathBuf {
    visp_dir(project).join("skills")
}

/// 返回 `~/.config/visp/skills`
pub fn skills_dir_global() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("skills"))
}

/// 返回 `{project}/.visp/agents`
pub fn agents_dir_project(project: &Path) -> PathBuf {
    visp_dir(project).join("agents")
}

/// 返回 `{project}/.visp/hooks`（项目级 hook 可执行文件目录）。
///
/// 项目级 hook 的 `command` 必须解析到该目录内的可执行文件（设计 D7/§8.2）；
/// 供后续信任校验与监听排除复用。
pub fn hooks_dir_project(project: &Path) -> PathBuf {
    visp_dir(project).join("hooks")
}

/// 返回 `~/.config/visp/agents`
pub fn agents_dir_global() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("agents"))
}

/// 返回 `~/.visp/hook-trust.toml`（项目级 hook 信任存储）。
///
/// 信任存储位于**全局数据目录**（[`global_data_dir`]），绝不写入项目仓库（设计 §8.2 / 计划 2a）。
pub fn hook_trust_file() -> Option<PathBuf> {
    global_data_dir().map(|d| d.join("hook-trust.toml"))
}

/// 返回 `{project}/.visp/webfetch.toml`
pub fn webfetch_toml_project(project: &Path) -> PathBuf {
    visp_dir(project).join("webfetch.toml")
}

/// 返回 `{project}/.visp/system-prompt.md`
pub fn system_prompt_project(project: &Path) -> PathBuf {
    visp_dir(project).join("system-prompt.md")
}

/// 返回 `~/.config/visp/system-prompt.md`
pub fn system_prompt_global() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("system-prompt.md"))
}

/// 返回 `~/.config/visp/AGENTS.md`
pub fn global_agents_md() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("AGENTS.md"))
}

/// 返回 `{project}/.visp/codegraph.db`
pub fn codegraph_db(project: &Path) -> PathBuf {
    visp_dir(project).join("codegraph.db")
}

/// 返回 `~/.visp/logs`（运行时日志目录）
pub fn log_dir() -> Option<PathBuf> {
    global_data_dir().map(|d| d.join("logs"))
}

/// 返回 `{temp_dir}/.visp/images`（图片缓存目录）
pub fn image_cache_dir() -> PathBuf {
    std::env::temp_dir().join(".visp").join("images")
}

/// 展开 `~/` 为 `$HOME/`，否则原样返回。
///
/// 若 `path` 以 `~/` 开头但 HOME 未设置，返回 `PathBuf::from(path)`（不展开）。
pub fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        home_dir()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(path))
    } else {
        PathBuf::from(path)
    }
}

/// visp-game 配置目录根（最高优先级配置层）。
///
/// 优先级：
/// 1. 环境变量 `VISP_GAME_CONFIG_DIR`
/// 2. `~/.config/visp-game`（默认）
///
/// 该目录下的配置覆盖所有其他配置源（全局 + 项目级）。
pub fn visp_game_config_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty_env_path("VISP_GAME_CONFIG_DIR") {
        return Some(dir);
    }

    // Preserve an explicitly supplied HOME (used by Git Bash and tests).
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home.join(".config").join("visp-game"));
    }

    #[cfg(windows)]
    if let Some(app_data) = non_empty_env_path("APPDATA") {
        return Some(app_data.join("visp-game"));
    }

    home_dir().map(|h| h.join(".config").join("visp-game"))
}

/// 返回 `~/.config/visp-game/daemon.toml`
pub fn daemon_toml_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("daemon.toml"))
}

/// 返回 `~/.config/visp-game/rules`
pub fn rules_dir_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("rules"))
}

/// 返回 `~/.config/visp-game/skills`
pub fn skills_dir_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("skills"))
}

/// 返回 `~/.config/visp-game/agents`
pub fn agents_dir_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("agents"))
}

/// 返回 `~/.config/visp-game/system-prompt.md`
pub fn system_prompt_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("system-prompt.md"))
}

/// 返回 `~/.config/visp-game/AGENTS.md`
pub fn visp_game_agents_md() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("AGENTS.md"))
}

/// 返回 `~/.config/visp-game/webfetch.toml`
pub fn webfetch_toml_visp_game() -> Option<PathBuf> {
    visp_game_config_dir().map(|d| d.join("webfetch.toml"))
}

/// 返回 `~/.config/visp/.startup-error`（daemon 启动失败时写入，launcher 读取后删除）
pub fn startup_error_file() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join(".startup-error"))
}

/// 解析 `AGENTS.md` 向上查找所用的**祖先链（目录列表，近先远后）**。
///
/// 这是加载器（`rules::discover_agents_md` 在此链上查存在的 `AGENTS.md`）与
/// daemon 监听计划（据此生成祖先监听目标）共用的**单一**边界解析入口，避免两处漂移。
///
/// 边界规则（设计 §5.1）：
/// 1. 某层目录含 `.git`（**目录或文件**，后者用于 worktree / submodule）→
///    把该层纳入链后**停止**向上；
/// 2. 未遇 `.git` 且项目位于 `home` 之下 → 到 `home` 层为止（**`home` 层含在内**）；
/// 3. 项目**不在 `home` 之下**（如 `/tmp/x`、`/opt/x`）→ **不向上**，只返回项目层；
/// 4. `home` 为 `None`（`$HOME` 不可解析）→ 只返回项目层。
///
/// 返回项均为**目录**（不含 `AGENTS.md` 文件名）；`home` 由调用方显式注入，
/// 生产入口见 [`agents_md_ancestors`]，测试可注入隔离的 `home`。
pub fn agents_md_ancestors_with_home(project: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    // 规则 3/4：项目不在 `home` 之下或 `home` 不可解析 → 不向上。
    let under_home = home.is_some_and(|h| project.starts_with(h));

    let mut current = Some(project.to_path_buf());
    while let Some(dir) = current {
        chain.push(dir.clone());

        // 规则 1：本层含 `.git` → 纳入后停止（优先于其余规则）。
        if dir.join(".git").exists() {
            break;
        }
        // 规则 3/4：不向上，仅项目层。
        if !under_home {
            break;
        }
        // 规则 2：到 `home` 层为止（含）。
        if home == Some(dir.as_path()) {
            break;
        }
        current = dir.parent().map(Path::to_path_buf);
    }

    chain
}

/// [`agents_md_ancestors_with_home`] 的生产入口：`home` 取 [`home_dir`]。
pub fn agents_md_ancestors(project: &Path) -> Vec<PathBuf> {
    agents_md_ancestors_with_home(project, home_dir().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn set_home(val: Option<&str>) {
        match val {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => {
                unsafe { std::env::remove_var("HOME") };
                #[cfg(windows)]
                for name in [
                    "USERPROFILE",
                    "HOMEDRIVE",
                    "HOMEPATH",
                    "APPDATA",
                    "LOCALAPPDATA",
                ] {
                    unsafe { std::env::remove_var(name) };
                }
            }
        }
    }

    #[test]
    fn test_project_dir() {
        let dir = project_dir();
        assert!(dir.is_absolute() || dir == *".");
    }

    #[test]
    fn test_visp_dir() {
        let project = Path::new("/my/project");
        assert_eq!(visp_dir(project), PathBuf::from("/my/project/.visp"));
    }

    #[test]
    #[serial]
    fn test_global_config_dir() {
        set_home(Some("/home/user"));
        assert_eq!(
            global_config_dir(),
            Some(PathBuf::from("/home/user/.config/visp"))
        );
    }

    #[test]
    #[serial]
    fn test_global_config_dir_no_home() {
        set_home(None);
        assert_eq!(global_config_dir(), None);
    }

    #[test]
    #[serial]
    fn test_global_config_dir_env_override() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_CONFIG_DIR", "/custom/config") };
        assert_eq!(global_config_dir(), Some(PathBuf::from("/custom/config")));
        unsafe { std::env::remove_var("VISP_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_global_config_dir_env_empty_falls_back() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_CONFIG_DIR", "") };
        assert_eq!(
            global_config_dir(),
            Some(PathBuf::from("/home/user/.config/visp"))
        );
        unsafe { std::env::remove_var("VISP_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_global_data_dir_env_override() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_DATA_DIR", "/custom/data") };
        assert_eq!(global_data_dir(), Some(PathBuf::from("/custom/data")));
        unsafe { std::env::remove_var("VISP_DATA_DIR") };
    }

    #[test]
    #[serial]
    fn test_daemon_toml_global_env_override() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_CONFIG_DIR", "/custom/config") };
        assert_eq!(
            daemon_toml_global(),
            Some(PathBuf::from("/custom/config/daemon.toml"))
        );
        unsafe { std::env::remove_var("VISP_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_global_data_dir() {
        set_home(Some("/home/user"));
        assert_eq!(global_data_dir(), Some(PathBuf::from("/home/user/.visp")));
    }

    #[test]
    #[serial]
    fn test_daemon_toml_paths() {
        let project = Path::new("/proj");
        assert_eq!(
            daemon_toml_project(project),
            PathBuf::from("/proj/.visp/daemon.toml")
        );
        set_home(Some("/home/user"));
        assert_eq!(
            daemon_toml_global(),
            Some(PathBuf::from("/home/user/.config/visp/daemon.toml"))
        );
    }

    #[test]
    #[serial]
    fn test_rules_dir_paths() {
        let project = Path::new("/proj");
        assert_eq!(
            rules_dir_project(project),
            PathBuf::from("/proj/.visp/rules")
        );
        set_home(Some("/home/user"));
        assert_eq!(
            rules_dir_global(),
            Some(PathBuf::from("/home/user/.config/visp/rules"))
        );
    }

    #[test]
    #[serial]
    fn test_skills_dir_paths() {
        let project = Path::new("/proj");
        assert_eq!(
            skills_dir_project(project),
            PathBuf::from("/proj/.visp/skills")
        );
        set_home(Some("/home/user"));
        assert_eq!(
            skills_dir_global(),
            Some(PathBuf::from("/home/user/.config/visp/skills"))
        );
    }

    #[test]
    #[serial]
    fn test_agents_dir_paths() {
        let project = Path::new("/proj");
        assert_eq!(
            agents_dir_project(project),
            PathBuf::from("/proj/.visp/agents")
        );
        set_home(Some("/home/user"));
        assert_eq!(
            agents_dir_global(),
            Some(PathBuf::from("/home/user/.config/visp/agents"))
        );
    }

    #[test]
    fn test_hooks_dir_project() {
        let project = Path::new("/proj");
        assert_eq!(
            hooks_dir_project(project),
            PathBuf::from("/proj/.visp/hooks")
        );
    }

    #[test]
    fn test_webfetch_toml_project() {
        let project = Path::new("/proj");
        assert_eq!(
            webfetch_toml_project(project),
            PathBuf::from("/proj/.visp/webfetch.toml")
        );
    }

    #[test]
    #[serial]
    fn test_system_prompt_paths() {
        let project = Path::new("/proj");
        assert_eq!(
            system_prompt_project(project),
            PathBuf::from("/proj/.visp/system-prompt.md")
        );
        set_home(Some("/home/user"));
        assert_eq!(
            system_prompt_global(),
            Some(PathBuf::from("/home/user/.config/visp/system-prompt.md"))
        );
    }

    #[test]
    #[serial]
    fn test_global_agents_md() {
        set_home(Some("/home/user"));
        assert_eq!(
            global_agents_md(),
            Some(PathBuf::from("/home/user/.config/visp/AGENTS.md"))
        );
    }

    #[test]
    fn test_codegraph_db() {
        let project = Path::new("/proj");
        assert_eq!(
            codegraph_db(project),
            PathBuf::from("/proj/.visp/codegraph.db")
        );
    }

    #[test]
    #[serial]
    fn test_log_dir() {
        set_home(Some("/home/user"));
        assert_eq!(log_dir(), Some(PathBuf::from("/home/user/.visp/logs")));
    }

    #[test]
    fn test_image_cache_dir() {
        let dir = image_cache_dir();
        assert!(dir.starts_with(std::env::temp_dir()));
        assert!(dir.ends_with(".visp/images"));
    }

    #[test]
    #[serial]
    fn test_expand_home_with_tilde() {
        set_home(Some("/home/user"));
        assert_eq!(expand_home("~/foo"), PathBuf::from("/home/user/foo"));
    }

    #[test]
    fn test_expand_home_without_tilde() {
        assert_eq!(expand_home("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(expand_home("relative/path"), PathBuf::from("relative/path"));
    }

    #[test]
    #[serial]
    fn test_expand_home_no_home() {
        set_home(None);
        // When HOME is not set, return the path as-is
        assert_eq!(expand_home("~/foo"), PathBuf::from("~/foo"));
    }

    #[test]
    #[serial]
    fn test_visp_game_config_dir() {
        set_home(Some("/home/user"));
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };
        assert_eq!(
            visp_game_config_dir(),
            Some(PathBuf::from("/home/user/.config/visp-game"))
        );
    }

    #[test]
    #[serial]
    fn test_visp_game_config_dir_no_home() {
        set_home(None);
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };
        assert_eq!(visp_game_config_dir(), None);
    }

    #[test]
    #[serial]
    fn test_visp_game_config_dir_env_override() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_GAME_CONFIG_DIR", "/custom/game-config") };
        assert_eq!(
            visp_game_config_dir(),
            Some(PathBuf::from("/custom/game-config"))
        );
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_visp_game_config_dir_env_empty_falls_back() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_GAME_CONFIG_DIR", "") };
        assert_eq!(
            visp_game_config_dir(),
            Some(PathBuf::from("/home/user/.config/visp-game"))
        );
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_visp_game_paths() {
        set_home(Some("/home/user"));
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };

        assert_eq!(
            daemon_toml_visp_game(),
            Some(PathBuf::from("/home/user/.config/visp-game/daemon.toml"))
        );
        assert_eq!(
            rules_dir_visp_game(),
            Some(PathBuf::from("/home/user/.config/visp-game/rules"))
        );
        assert_eq!(
            skills_dir_visp_game(),
            Some(PathBuf::from("/home/user/.config/visp-game/skills"))
        );
        assert_eq!(
            agents_dir_visp_game(),
            Some(PathBuf::from("/home/user/.config/visp-game/agents"))
        );
        assert_eq!(
            system_prompt_visp_game(),
            Some(PathBuf::from(
                "/home/user/.config/visp-game/system-prompt.md"
            ))
        );
        assert_eq!(
            visp_game_agents_md(),
            Some(PathBuf::from("/home/user/.config/visp-game/AGENTS.md"))
        );
        assert_eq!(
            webfetch_toml_visp_game(),
            Some(PathBuf::from("/home/user/.config/visp-game/webfetch.toml"))
        );
    }

    #[test]
    #[serial]
    fn test_visp_game_paths_env_override() {
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_GAME_CONFIG_DIR", "/custom/game") };
        assert_eq!(
            daemon_toml_visp_game(),
            Some(PathBuf::from("/custom/game/daemon.toml"))
        );
        assert_eq!(
            rules_dir_visp_game(),
            Some(PathBuf::from("/custom/game/rules"))
        );
        assert_eq!(
            skills_dir_visp_game(),
            Some(PathBuf::from("/custom/game/skills"))
        );
        unsafe { std::env::remove_var("VISP_GAME_CONFIG_DIR") };
    }

    #[test]
    #[serial]
    fn test_home_dir() {
        set_home(Some("/home/user"));
        assert_eq!(home_dir(), Some(PathBuf::from("/home/user")));
    }

    #[test]
    #[serial]
    fn test_exclusive_config_dir_redirects_global() {
        // 独占模式下 global_config_dir 直接返回独占目录，且优先于 VISP_CONFIG_DIR 环境变量
        set_home(Some("/home/user"));
        unsafe { std::env::set_var("VISP_CONFIG_DIR", "/env/config") };
        set_exclusive_config_dir(Some(PathBuf::from("/exclusive/run_home")));

        assert!(is_exclusive_config_mode());
        assert_eq!(
            exclusive_config_dir(),
            Some(PathBuf::from("/exclusive/run_home"))
        );
        assert_eq!(
            global_config_dir(),
            Some(PathBuf::from("/exclusive/run_home"))
        );
        assert_eq!(
            daemon_toml_global(),
            Some(PathBuf::from("/exclusive/run_home/daemon.toml"))
        );
        assert_eq!(
            rules_dir_global(),
            Some(PathBuf::from("/exclusive/run_home/rules"))
        );
        assert_eq!(
            skills_dir_global(),
            Some(PathBuf::from("/exclusive/run_home/skills"))
        );
        assert_eq!(
            agents_dir_global(),
            Some(PathBuf::from("/exclusive/run_home/agents"))
        );
        assert_eq!(
            global_agents_md(),
            Some(PathBuf::from("/exclusive/run_home/AGENTS.md"))
        );
        assert_eq!(
            system_prompt_global(),
            Some(PathBuf::from("/exclusive/run_home/system-prompt.md"))
        );

        // 项目级路径函数不受独占模式影响（返回值不变，由调用方守卫跳过）
        let project = Path::new("/proj");
        assert_eq!(
            daemon_toml_project(project),
            PathBuf::from("/proj/.visp/daemon.toml")
        );
        assert_eq!(
            rules_dir_project(project),
            PathBuf::from("/proj/.visp/rules")
        );

        // 复位：退出独占模式后恢复默认行为
        set_exclusive_config_dir(None);
        assert!(!is_exclusive_config_mode());
        assert_eq!(exclusive_config_dir(), None);
        assert_eq!(
            global_config_dir(),
            Some(PathBuf::from("/env/config"))
        );

        unsafe { std::env::remove_var("VISP_CONFIG_DIR") };
    }
}
