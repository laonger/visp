use crate::path::validate_path;
use crate::truncate::{DEFAULT_MAX_OUTPUT_BYTES, truncate_output};
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;
use visp_core::tool::{Tool, ToolContext, ToolResult};

const GREP_TIMEOUT_SECS: u64 = 30;

/// grep 结果命中 run_esbuild 构建产物时的提示行
const GREP_BUILT_HINT: &str =
    "ℹ️ 以上结果包含构建产物文件（run_esbuild 输出，勿直接修改）。请改对应源码后重新构建。";

const EXCLUDE_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
    "dist",
    "build",
];

/// 检查 rg (ripgrep) 是否可用
fn has_rg() -> bool {
    // `which` is not a standard Windows command. Asking rg for its version
    // works consistently on Windows, macOS, Linux, and Git Bash.
    std::process::Command::new("rg")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn powershell_array<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let items = values.map(powershell_quote).collect::<Vec<_>>().join(", ");
    format!("@({items})")
}

/// 构建 grep/rg 命令参数
fn build_grep_args(
    pattern: &str,
    path: &str,
    use_rg: bool,
    exclude_dirs: &[String],
    include: Option<&str>,
    context_lines: usize,
    max_matches: usize,
) -> (&'static str, Vec<String>) {
    if use_rg {
        let mut args: Vec<String> = vec!["-n".into()];
        for dir in EXCLUDE_DIRS {
            args.push("-g".into());
            args.push(format!("!{}", dir));
        }
        for dir in exclude_dirs {
            args.push("-g".into());
            args.push(format!("!{}", dir));
        }
        if let Some(inc) = include {
            args.push("-g".into());
            args.push(inc.into());
        }
        if context_lines > 0 {
            args.push("-C".into());
            args.push(context_lines.to_string());
        }
        if max_matches > 0 {
            args.push("-m".into());
            args.push(max_matches.to_string());
        }
        args.push("--".into());
        args.push(pattern.into());
        args.push(path.into());
        ("rg", args)
    } else if cfg!(windows) {
        let excludes = powershell_array(
            EXCLUDE_DIRS
                .iter()
                .copied()
                .chain(exclude_dirs.iter().map(String::as_str)),
        );
        let include_filter = include
            .map(|pattern| {
                let quoted = powershell_quote(pattern);
                format!(" -and ($_.Name -like {quoted} -or $relative -like {quoted})")
            })
            .unwrap_or_default();
        let context_arg = if context_lines > 0 {
            format!(" -Context {context_lines},{context_lines}")
        } else {
            String::new()
        };
        let script = format!(
            "$root = (Resolve-Path -LiteralPath {path}).Path.TrimEnd([char]92, [char]47); $excluded = {excludes}; Get-ChildItem -LiteralPath {path} -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object {{ $parts = $_.FullName -split '[\\\\/]'; $relative = $_.FullName.Substring($root.Length).TrimStart([char]92, [char]47).Replace([char]92, [char]47); ($parts | Where-Object {{ $excluded -contains $_ }}).Count -eq 0{include_filter} -and ([IO.File]::ReadAllBytes($_.FullName) -notcontains 0) }} | ForEach-Object {{ Select-String -LiteralPath $_.FullName -Pattern {pattern} -CaseSensitive:$false{context_arg} -ErrorAction SilentlyContinue }} | Select-Object -First {max_matches} | ForEach-Object {{ \"{{0}}:{{1}}:{{2}}\" -f $_.Path, $_.LineNumber, $_.Line }}",
            excludes = excludes,
            path = powershell_quote(path),
            pattern = powershell_quote(pattern),
            include_filter = include_filter,
            context_arg = context_arg,
            max_matches = max_matches,
        );
        (
            "powershell.exe",
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                script,
            ],
        )
    } else {
        let mut args: Vec<String> = vec!["-rnI".into()];
        if cfg!(target_os = "linux") {
            args.push("-P".into());
        }
        if context_lines > 0 {
            args.push("-C".into());
            args.push(context_lines.to_string());
        }
        if max_matches > 0 {
            args.push("-m".into());
            args.push(max_matches.to_string());
        }
        args.push(pattern.into());
        args.push(path.into());
        ("grep", args)
    }
}

/// 构建 glob 命令参数
fn build_glob_args(pattern: &str, path: &str, use_rg: bool) -> (&'static str, Vec<String>) {
    if use_rg {
        (
            "rg",
            vec!["--files".into(), "-g".into(), pattern.into(), path.into()],
        )
    } else if cfg!(windows) {
        let excludes = powershell_array(EXCLUDE_DIRS.iter().copied());
        let script = format!(
            "$root = (Resolve-Path -LiteralPath {path}).Path.TrimEnd([char]92, [char]47); $excluded = {excludes}; Get-ChildItem -LiteralPath {path} -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object {{ $parts = $_.FullName -split '[\\\\/]'; $relative = $_.FullName.Substring($root.Length).TrimStart([char]92, [char]47).Replace([char]92, [char]47); ($parts | Where-Object {{ $excluded -contains $_ }}).Count -eq 0 -and ($_.Name -like {pattern} -or $relative -like {pattern}) }} | Sort-Object LastWriteTime -Descending | ForEach-Object {{ $_.FullName.Substring($root.Length).TrimStart([char]92, [char]47).Replace([char]92, [char]47) }}",
            excludes = excludes,
            path = powershell_quote(path),
            pattern = powershell_quote(pattern),
        );
        (
            "powershell.exe",
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                script,
            ],
        )
    } else {
        ("find", vec![path.into(), "-name".into(), pattern.into()])
    }
}

/// 执行命令并处理超时/错误，返回 (stdout, stderr)
async fn run_command(
    program: &str,
    args: &[String],
    timeout_secs: u64,
    working_dir: Option<&std::path::Path>,
) -> Result<(String, String), ToolResult> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(dir) = working_dir {
        cmd.current_dir(dir);
    }
    let cmd_output = match timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            return Err(ToolResult::error(format!(
                "Failed to execute {}: {}",
                program, e
            )));
        }
        Err(_) => {
            return Err(ToolResult::error(format!(
                "{} timed out after {}s",
                program, timeout_secs
            )));
        }
    };

    let stdout = String::from_utf8_lossy(&cmd_output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&cmd_output.stderr).to_string();
    Ok((stdout, stderr))
}

/// 从 grep/rg 输出中提取每行开头的文件路径 token。
/// rg 匹配行形如 `path:line:content`，上下文行形如 `path-line-content`；
/// 取第一个后跟数字的 ':' 或 '-' 之前的片段作为路径，避免路径本身含 '-' 时误切。
fn extract_path_tokens(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let bytes = line.as_bytes();
            for (i, &b) in bytes.iter().enumerate() {
                if (b == b':' || b == b'-') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    return Some(&line[..i]);
                }
            }
            None
        })
        .collect()
}

/// 检查 grep 输出中是否包含本会话 run_esbuild 的构建产物文件路径。
/// session_id 为 None（单测场景）时直接返回 false，完全走原逻辑。
fn grep_output_hits_built_outfile(
    output: &str,
    session_id: Option<&str>,
    working_dir: &Path,
) -> bool {
    let Some(sid) = session_id else {
        return false;
    };
    let outfiles = visp_core::session_state::global().built_outfiles(sid);
    if outfiles.is_empty() {
        return false;
    }
    let built: Vec<PathBuf> = outfiles
        .iter()
        .map(|o| crate::file::normalize_abs_path(Path::new(o), working_dir))
        .collect();
    extract_path_tokens(output).iter().any(|tok| {
        built.contains(&crate::file::normalize_abs_path(Path::new(tok), working_dir))
    })
}

/// Grep 内容搜索，支持 per-tool 配置
pub struct Grep {
    timeout_secs: u64,
    exclude_dirs: Vec<String>,
}

impl Default for Grep {
    fn default() -> Self {
        Self {
            timeout_secs: GREP_TIMEOUT_SECS,
            exclude_dirs: Vec::new(),
        }
    }
}

impl Grep {
    /// 从 daemon 配置的 raw toml 值构造
    /// raw = config.tool.get("grep") → Option<&toml::Value>
    pub fn from_toml(raw: Option<&toml::Value>) -> Self {
        let mut timeout = GREP_TIMEOUT_SECS;
        let mut exclude: Vec<String> = Vec::new();

        if let Some(config) = raw.and_then(|v| v.as_table()) {
            if let Some(t) = config.get("timeout_secs").and_then(|v| v.as_integer())
                && t > 0
            {
                timeout = t as u64;
            }
            if let Some(dirs) = config.get("exclude_dirs").and_then(|v| v.as_array()) {
                exclude = dirs
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
            }
        }

        Self {
            timeout_secs: timeout,
            exclude_dirs: exclude,
        }
    }
}

#[async_trait]
impl Tool for Grep {
    fn name(&self) -> &str {
        "grep"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "Search file contents using regular expressions. \
         Use this to find code patterns, error messages, or any text across the project. \
         Uses ripgrep for fast recursive search. \
         Binary files and hidden directories are excluded by default. \
         Supports full regex syntax (e.g., 'fn\\\\s+\\\\w+' for function definitions)."
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Regular expression pattern to search for."
                },
                "path": {
                    "type": "string",
                    "description": "Optional search path (directory), relative to project root. Defaults to the working directory."
                },
                "include": {
                    "type": "string",
                    "description": "Optional glob pattern to filter files (e.g., '*.rs'). Passed to rg's -g option."
                },
                "context": {
                    "type": "integer",
                    "description": "Number of context lines to show around each match (0-50, clamped if exceeded). Default: 0."
                },
                "max_matches": {
                    "type": "integer",
                    "description": "Maximum number of matches to return (1-500, clamped if exceeded). Default: 50."
                }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let pattern = match arguments.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::error("Missing required parameter: pattern"),
        };

        let search_path = match arguments
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(p) => {
                let user_path = PathBuf::from(p);
                match validate_path(&user_path, &context.working_dir) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::error(e),
                }
            }
            None => context.working_dir.clone(),
        };

        // 使用相对路径（从 project root 算起），避免 rg 输出绝对路径浪费 token
        let relative = search_path
            .strip_prefix(&context.working_dir)
            .unwrap_or(&search_path);
        let path_str = match relative.to_str() {
            Some(s) if !s.is_empty() => s,
            _ => ".", // 当搜索路径就是 working_dir 本身时，用 "." 表示当前目录
        };

        let include = arguments
            .get("include")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());

        let context_lines = match arguments.get("context").and_then(|v| v.as_i64()) {
            Some(c) if c > 50 => 50_usize,
            Some(c) if c > 0 => c as usize,
            _ => 0,
        };

        let max_matches = match arguments.get("max_matches").and_then(|v| v.as_i64()) {
            Some(m) if m > 500 => 500_usize,
            Some(m) if m <= 0 => 1_usize,
            Some(m) => m as usize,
            None => 50_usize,
        };

        let use_rg = has_rg();
        let (program, args) = build_grep_args(
            pattern,
            path_str,
            use_rg,
            &self.exclude_dirs,
            include,
            context_lines,
            max_matches,
        );

        let (stdout, stderr) = match run_command(
            program,
            &args,
            self.timeout_secs,
            Some(&context.working_dir),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return e,
        };

        if !stdout.is_empty() {
            let warning = if !use_rg && cfg!(windows) {
                "Note: ripgrep not found, falling back to PowerShell Select-String. Install ripgrep for better performance.\n"
            } else if !use_rg {
                "Note: ripgrep not found, falling back to grep. Install ripgrep for better performance and regex support.\n"
            } else {
                ""
            };
            let truncated = truncate_output(&stdout, DEFAULT_MAX_OUTPUT_BYTES);
            let mut output = if warning.is_empty() {
                truncated
            } else {
                format!("{warning}{truncated}")
            };
            // 结果中包含本会话构建产物时，在末尾追加提示（对完整 stdout 判断，避免截断漏检）
            if grep_output_hits_built_outfile(
                &stdout,
                context.session_id.as_deref(),
                &context.working_dir,
            ) {
                output.push('\n');
                output.push_str(GREP_BUILT_HINT);
            }
            ToolResult::success(output)
        } else {
            if !stderr.trim().is_empty() {
                ToolResult::error(format!("{} error: {}", program, stderr.trim()))
            } else {
                ToolResult::success(format!("No matches found for pattern: {}", pattern))
            }
        }
    }
}

/// Glob 文件名搜索，支持 per-tool 配置
pub struct Glob {
    timeout_secs: u64,
}

impl Default for Glob {
    fn default() -> Self {
        Self {
            timeout_secs: GREP_TIMEOUT_SECS,
        }
    }
}

impl Glob {
    /// 从 daemon 配置的 raw toml 值构造
    /// raw = config.tool.get("glob") → Option<&toml::Value>
    pub fn from_toml(raw: Option<&toml::Value>) -> Self {
        let mut timeout = GREP_TIMEOUT_SECS;

        if let Some(config) = raw.and_then(|v| v.as_table())
            && let Some(t) = config.get("timeout_secs").and_then(|v| v.as_integer())
            && t > 0
        {
            timeout = t as u64;
        }

        Self {
            timeout_secs: timeout,
        }
    }
}

#[async_trait]
impl Tool for Glob {
    fn name(&self) -> &str {
        "glob"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "Find files by filename pattern using glob/wildcard matching. \
         Use this to locate files when you know the name pattern but not the path. \
         Supports patterns like '**/*.rs', 'src/**/test*.ts', '*.toml'. \
         Results are sorted by modification time (newest first). \
         Uses ripgrep for fast recursive search."
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Glob pattern to match filenames (e.g., '**/*.rs', '*.toml')."
                },
                "path": {
                    "type": "string",
                    "description": "Optional search directory, relative to project root. Defaults to working directory."
                }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let pattern = match arguments.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::error("Missing required parameter: pattern"),
        };

        let search_path = match arguments
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(p) => {
                let user_path = PathBuf::from(p);
                match validate_path(&user_path, &context.working_dir) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::error(e),
                }
            }
            None => context.working_dir.clone(),
        };

        // 使用相对路径（从 project root 算起），避免 rg/find 输出绝对路径浪费 token
        let relative = search_path
            .strip_prefix(&context.working_dir)
            .unwrap_or(&search_path);
        let path_str = match relative.to_str() {
            Some(s) if !s.is_empty() => s,
            _ => ".",
        };

        let use_rg = has_rg();
        let (program, args) = build_glob_args(pattern, path_str, use_rg);

        let (stdout, stderr) = match run_command(
            program,
            &args,
            self.timeout_secs,
            Some(&context.working_dir),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return e,
        };

        if stdout.is_empty() {
            if stderr.trim().is_empty() {
                ToolResult::success(format!("No matches found for pattern: {}", pattern))
            } else {
                ToolResult::error(format!("{} error: {}", program, stderr.trim()))
            }
        } else {
            let warning = if !use_rg && cfg!(windows) {
                "Note: ripgrep not found, falling back to PowerShell Get-ChildItem. Install ripgrep for better performance.\n"
            } else if !use_rg {
                "Note: ripgrep not found, falling back to find. Install ripgrep for better performance.\n"
            } else {
                ""
            };
            let truncated = truncate_output(&stdout, DEFAULT_MAX_OUTPUT_BYTES);
            let output = if warning.is_empty() {
                truncated
            } else {
                format!("{warning}{truncated}")
            };
            ToolResult::success(output)
        }
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
