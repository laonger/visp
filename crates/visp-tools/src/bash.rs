use async_trait::async_trait;
use std::time::Duration;
use tokio::time::timeout;
use visp_core::tool::{Tool, ToolContext, ToolResult};

use crate::path::validate_path;
use crate::truncate::{DEFAULT_MAX_OUTPUT_BYTES, truncate_output};

const DEFAULT_TIMEOUT_SECS: u64 = 60;
const OUTPUT_DRAIN_TIMEOUT_SECS: u64 = 5;
const BLOCKED_COMMANDS: &[&str] = &["sudo", "rm -rf /", "chmod 777", "chmod 7777"];

/// 必须经过用户审批才能执行的远程访问命令（ssh / scp / rsync）。
/// 词边界匹配，避免误伤 sshd、rsyncd 等无关词。
const APPROVAL_REQUIRED_COMMANDS: &[&str] = &["ssh", "scp", "rsync"];

/// Bash 命令执行工具，支持 per-tool 配置
pub struct Bash {
    blocked_commands: Vec<String>,
    default_timeout_secs: u64,
    max_output_bytes: usize,
    /// Per-read inactivity bound for draining stdout/stderr (see `drain_pipe`).
    drain_timeout: Duration,
}

impl Default for Bash {
    fn default() -> Self {
        Self {
            blocked_commands: Vec::new(),
            default_timeout_secs: DEFAULT_TIMEOUT_SECS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            drain_timeout: Duration::from_secs(OUTPUT_DRAIN_TIMEOUT_SECS),
        }
    }
}

impl Bash {
    /// 从 daemon 配置的 raw toml 值构造
    pub fn from_toml(raw: Option<&toml::Value>) -> Self {
        let mut blocked: Vec<String> = Vec::new();
        let mut timeout = DEFAULT_TIMEOUT_SECS;
        let mut max_output = DEFAULT_MAX_OUTPUT_BYTES;

        if let Some(config) = raw.and_then(|v| v.as_table()) {
            if let Some(cmds) = config.get("blocked_commands").and_then(|v| v.as_array()) {
                blocked = cmds
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
            }
            if let Some(t) = config
                .get("default_timeout_secs")
                .and_then(|v| v.as_integer())
                && t > 0
            {
                timeout = t as u64;
            }
            if let Some(o) = config.get("max_output_bytes").and_then(|v| v.as_integer())
                && o > 0
            {
                max_output = o as usize;
            }
        }

        Self {
            blocked_commands: blocked,
            default_timeout_secs: timeout,
            max_output_bytes: max_output,
            drain_timeout: Duration::from_secs(OUTPUT_DRAIN_TIMEOUT_SECS),
        }
    }

    /// 检查命令是否命中黑名单（内置 + 自定义）
    ///
    /// 单词黑名单（如 "sudo"、"node"）做词边界匹配，避免误伤 node_modules 等；
    /// 多词黑名单（如 "rm -rf /"）保持子串匹配（现状）。
    fn is_blocked(&self, command: &str) -> bool {
        let lower = command.to_lowercase();
        BLOCKED_COMMANDS
            .iter()
            .copied()
            .chain(self.blocked_commands.iter().map(|s| s.as_str()))
            .any(|b| match b.trim() {
                "" => false,
                word if word.contains(' ') => lower.contains(word),
                word => is_command_word(&lower, word),
            })
    }

    /// 判断 bash 命令是否包含删除/清理等危险操作。
    ///
    /// 判定基于语法位置而非整条命令的子串匹配：
    /// - 危险动词必须位于命令段首（允许 sudo/env/nice/timeout 等包装前缀）
    /// - 重定向按目标 token 判定，仅系统关键路径（`/dev/null` 除外）危险
    /// - 引号、`[[ ]]` / `(( ))`、heredoc 正文中的内容不参与判定
    fn is_destructive_command(&self, command: &str) -> bool {
        has_destructive_redirect(command) || has_destructive_verb(command)
    }

    /// 判断 bash 命令是否包含需要用户审批的远程访问命令（ssh/scp/rsync）。
    /// 词边界匹配：`ssh user@host` 命中，`sshd`、路径中的 `verify_ssh_key` 不命中。
    fn contains_approval_required_command(&self, command: &str) -> bool {
        let lower = command.to_lowercase();
        APPROVAL_REQUIRED_COMMANDS
            .iter()
            .any(|cmd| is_command_word(&lower, cmd))
    }
}

#[async_trait]
impl Tool for Bash {
    fn name(&self) -> &str {
        "bash"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "Execute a single shell command string on the host system with the user's permissions. \
         Use this for running scripts, build tools, git operations, file manipulation, and other CLI tasks. \
         IMPORTANT: ALWAYS wrap file/directory paths in double or single quotes when they appear in commands \
         (e.g. ls -la \"/path/with spaces/file\"); project paths frequently contain spaces, unquoted paths will break. \
         The command runs in a persistent shell session with timeout control. \
         Not suitable for interactive programs (no stdin/stdout). \
         Blocked commands: sudo, rm -rf with top-level paths. \
         Requires user approval: ssh, scp, rsync and any command containing them \
         (remote access always asks for permission). \
         Timeout is configurable (default 120s, max 600s)."
    }

    fn parameters(&self) -> serde_json::Value {
        // 动态反映实际黑名单（内置 + 配置），让 agent 知道哪些命令被禁，
        // 避免浪费时间构造会被拦截的命令。
        let mut blocked: Vec<&str> = BLOCKED_COMMANDS.to_vec();
        for b in &self.blocked_commands {
            let t = b.trim();
            if !t.is_empty() {
                blocked.push(t);
            }
        }
        let blocked_str = if blocked.is_empty() {
            "none".to_string()
        } else {
            blocked.join(", ")
        };
        let cmd_desc = format!(
            "Shell command string to execute. Can include pipes, redirects, and multiple commands \
             separated by && or ;. ALWAYS wrap file/directory paths in quotes (paths may contain \
             spaces, e.g. \"/Users/me/project folder/file.txt\" - unquoted paths will break). \
             Blocked commands: {blocked_str}."
        );
        serde_json::json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "minLength": 1,
                    "description": cmd_desc,
                },
                "description": {
                    "type": "string",
                    "description": "Optional brief description of what this command does (5-10 words). Shown to the user during approval."
                },
                "timeout": {
                    "type": "integer",
                    "description": "Optional timeout in milliseconds (default: 120000, max: 600000)."
                },
                "workdir": {
                    "type": "string",
                    "description": "Optional working directory. Defaults to the project root."
                }
            },
            "required": ["command"]
        })
    }

    fn requires_approval_for(&self, arguments: &serde_json::Value) -> bool {
        arguments
            .get("command")
            .and_then(|v| v.as_str())
            .map(|cmd| {
                self.is_destructive_command(cmd) || self.contains_approval_required_command(cmd)
            })
            .unwrap_or(false)
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let command = match arguments.get("command").and_then(|v| v.as_str()) {
            Some(cmd) if !cmd.trim().is_empty() => cmd,
            Some(_) => return ToolResult::error("Command is empty"),
            None => return ToolResult::error("Missing required parameter: command"),
        };

        if self.is_blocked(command) {
            return ToolResult::error(format!("Command blocked by safety blacklist: {}", command));
        }

        let timeout_secs = arguments
            .get("timeout")
            .and_then(|v| v.as_u64())
            .unwrap_or(self.default_timeout_secs);

        // Resolve working directory: explicit `workdir` param (validated) or fallback to context.
        let workdir = match arguments.get("workdir").and_then(|v| v.as_str()) {
            Some(wd) if !wd.trim().is_empty() => {
                match validate_path(std::path::Path::new(wd), &context.working_dir) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::error(format!("Invalid workdir: {}", e)),
                }
            }
            _ => context.working_dir.clone(),
        };

        tracing::info!(
            command = %truncate_for_log(command, 200),
            timeout_secs,
            workdir = %workdir.display(),
            "bash: executing command"
        );

        // Spawn the child instead of using `Command::output()` so we keep a
        // handle that can be explicitly killed when the timeout elapses.
        // `kill_on_drop(true)` guarantees the child is terminated even if the
        // surrounding future/task is dropped or cancelled.
        // Build a std Command so we can put the child in its own process group on
        // unix. This lets a timeout kill the entire process tree: some shells
        // (e.g. dash on Debian/Ubuntu) fork instead of exec'ing the command, so
        // killing only the direct child would leave orphaned grandchildren behind.
        let mut std_cmd = std::process::Command::new("sh");
        std_cmd
            .arg("-c")
            .arg(command)
            .current_dir(&workdir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // New process group whose pgid == the child's pid, so we can signal
            // the whole group with kill(-pgid, SIGKILL).
            std_cmd.process_group(0);
        }
        let mut child = match tokio::process::Command::from(std_cmd)
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return ToolResult::error(format!("Failed to spawn command: {}", e)),
        };

        // Capture the pid immediately: `Child::id()` returns None once the child
        // has been reaped, and the timeout path must never silently skip the
        // process-group kill (that would orphan the shell's grandchildren).
        // The child leads its own group (`process_group(0)`), so pid == pgid.
        #[cfg(unix)]
        let child_pid = child.id();
        // `kill_on_drop(true)` only SIGKILLs the direct child. If this future is
        // cancelled (caller aborts, client disconnects) the shell's grandchildren
        // would survive as orphans, so tie that whole group's fate to the future.
        #[cfg(unix)]
        let mut group_guard = child_pid.map(ProcessGroupGuard::new);

        // Drain stdout/stderr concurrently with waiting; otherwise a chatty
        // child can block forever on a full pipe buffer and never exit.
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        // Each read is individually bounded so a silent child neither deadlocks
        // the pipe nor gets SIGPIPE when it finally writes. The stop signal lets
        // the tasks return once the child is reaped even if an orphaned
        // grandchild still holds the pipe write end open.
        let (drain_stop_tx, drain_stop_rx) = tokio::sync::watch::channel(false);
        let drain_timeout = self.drain_timeout;
        let stdout_task = {
            let stop = drain_stop_rx.clone();
            tokio::spawn(async move {
                match stdout_pipe {
                    Some(pipe) => drain_pipe(pipe, stop, drain_timeout).await,
                    None => Vec::new(),
                }
            })
        };
        let stderr_task = {
            let stop = drain_stop_rx;
            tokio::spawn(async move {
                match stderr_pipe {
                    Some(pipe) => drain_pipe(pipe, stop, drain_timeout).await,
                    None => Vec::new(),
                }
            })
        };

        let status = tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
                // Timeout elapsed: kill the whole process tree (the shell may have
                // forked) and reap the direct child so no zombie is left behind.
                let _ = child.start_kill();
                #[cfg(unix)]
                if let Some(pid) = child_pid {
                    kill_process_group(pid);
                    // The group is already dead; disarming keeps the guard from
                    // re-signalling a pgid the OS could have recycled meanwhile.
                    if let Some(guard) = group_guard.as_mut() {
                        guard.disarm();
                    }
                }
                // SIGKILL lands at once on runnable processes but not on one in
                // uninterruptible sleep, so bound the reap: the tool must always
                // return instead of hanging its caller.
                let _ = timeout(
                    Duration::from_secs(KILL_REAP_TIMEOUT_SECS),
                    child.wait(),
                )
                .await;
                None
            }
            status = child.wait() => {
                Some(status)
            }
        };

        // The command finished on its own, so anything it deliberately left behind
        // (e.g. `npm run dev &`) is the caller's business: do not kill that group.
        #[cfg(unix)]
        if let Some(guard) = group_guard.as_mut().filter(|_| status.is_some()) {
            guard.disarm();
        }

        // The child has exited or been killed: tell the drain tasks to stop.
        // They flush whatever is already buffered and return, even if an
        // orphaned grandchild (e.g. `npm run dev &`) still holds the pipe open.
        let _ = drain_stop_tx.send(true);

        // The reads complete once the pipe write ends are closed (child exited
        // or was killed) or the stop signal above fired.
        let stdout_bytes = stdout_task.await.unwrap_or_default();
        let stderr_bytes = stderr_task.await.unwrap_or_default();
        let mut combined = String::new();
        if !stdout_bytes.is_empty() {
            combined.push_str(&String::from_utf8_lossy(&stdout_bytes));
        }
        if !stderr_bytes.is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&String::from_utf8_lossy(&stderr_bytes));
        }
        let truncated = truncate_output(&combined, self.max_output_bytes);

        match status {
            Some(Ok(output_status)) => {
                tracing::info!(
                    exit_code = ?output_status.code(),
                    output_len = truncated.len(),
                    "bash: command completed"
                );
                if output_status.success() {
                    ToolResult::success(truncated)
                } else {
                    ToolResult::error(format!(
                        "Command failed with exit code {}:\n{}",
                        output_status.code().unwrap_or(-1),
                        truncated
                    ))
                }
            }
            Some(Err(e)) => {
                tracing::warn!(error = %e, "bash: command execution error");
                ToolResult::error(format!("Failed to execute command: {}", e))
            }
            None => {
                tracing::warn!(timeout_secs, "bash: command timed out, process killed");
                ToolResult::error(format!("Command timed out after {} seconds", timeout_secs))
            }
        }
    }
}

/// Drain a child's output pipe chunk by chunk.
///
/// Each `read` is individually bounded by `inactivity`. A read timeout does
/// **not** drop the pipe (which would make a later write fail with SIGPIPE and
/// lose output): the loop simply retries, so a command that stays silent longer
/// than `inactivity` (e.g. `curl -o file`, `sleep 6; echo hi`) can still produce
/// output afterwards.
///
/// `stop` is signalled once the child has been waited for (normally or after a
/// timeout kill). It makes this task return even when an orphaned grandchild
/// keeps the pipe write end open forever; data already buffered is flushed
/// first, so normal output is never dropped.
async fn drain_pipe<R>(
    mut pipe: R,
    mut stop: tokio::sync::watch::Receiver<bool>,
    inactivity: Duration,
) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];

    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            read = timeout(inactivity, pipe.read(&mut chunk)) => match read {
                // EOF or a hard read error means this pipe is done.
                Ok(Ok(0)) | Ok(Err(_)) => return buf,
                Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
                // Inactivity timeout: keep the pipe open and wait for more.
                Err(_) => {}
            },
        }
    }

    // Stop was signalled while something (possibly an orphan) may still hold the
    // write end. Flush what is already buffered without risking a long block.
    let flush_deadline = tokio::time::Instant::now() + Duration::from_millis(100);
    loop {
        let remaining = flush_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match timeout(remaining, pipe.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
        }
    }

    buf
}

/// Upper bound on reaping a just-SIGKILLed child. SIGKILL reaches runnable
/// processes at once, but one stuck in uninterruptible sleep (e.g. blocked on a
/// dead network mount) cannot be reaped until it returns; the tool must still
/// return rather than hang its caller forever.
#[cfg(unix)]
const KILL_REAP_TIMEOUT_SECS: u64 = 5;

/// Armed for as long as a spawned command may have survivors left in its process
/// group; on drop it SIGKILLs that whole group unless disarmed.
///
/// `kill_on_drop(true)` on the tokio `Child` covers only the direct child, so a
/// cancelled `execute` future (task abort, client disconnect) would leave the
/// shell's grandchildren orphaned. This guard closes that hole. It is disarmed
/// once the group cannot hold survivors we care about: after the timeout path
/// already killed it, and on normal completion so that a deliberately
/// backgrounded process (`npm run dev &`) still survives as before.
#[cfg(unix)]
struct ProcessGroupGuard {
    pgid: u32,
    armed: bool,
}

#[cfg(unix)]
impl ProcessGroupGuard {
    fn new(pgid: u32) -> Self {
        Self { pgid, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if self.armed {
            kill_process_group(self.pgid);
        }
    }
}

/// Kill the entire process group led by `pid` (the child was spawned with
/// `process_group(0)`, so its pid == its pgid). SIGKILL so grandchildren
/// cannot be left running; ESRCH (group already gone) is ignored.
#[cfg(unix)]
fn kill_process_group(pid: u32) {
    // SAFETY: `kill(2)` with a negated pid targets a process group and has no
    // memory-safety requirements. A stale/reused pgid is the only risk, kept
    // negligible because we call this immediately after the child timed out.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

/// Truncate a string for log output while keeping it on a single line.
fn truncate_for_log(s: &str, max_len: usize) -> String {
    let mut end = max_len.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    if end >= s.len() {
        s.to_string()
    } else {
        format!("{}... [truncated]", &s[..end])
    }
}

// ── 审批判定的语法感知辅助（私有） ───────────────────────────────────

/// 命令中被视为“数据”的字节区间：引号内容（含引号本身）、
/// `[[ ]]` / `(( ))` 整体、heredoc 正文。这些区间不参与
/// 命令段切分、动词判定与重定向判定。
#[derive(Debug, Default)]
struct DataRegions {
    ranges: Vec<(usize, usize)>,
    /// 出现未闭合的 heredoc 时置位：按保守原则视为危险。
    unclosed_heredoc: bool,
}

impl DataRegions {
    fn contains(&self, idx: usize) -> bool {
        self.ranges
            .iter()
            .any(|&(start, end)| idx >= start && idx < end)
    }

    fn push(&mut self, start: usize, end: usize) {
        if start < end {
            self.ranges.push((start, end));
        }
    }
}

/// 单遍扫描命令，标记数据区（引号 / `[[ ]]` / `(( ))` / heredoc 正文）。
fn scan_data_regions(command: &str) -> DataRegions {
    let bytes = command.as_bytes();
    let len = bytes.len();
    let mut regions = DataRegions::default();
    let mut i = 0;

    while i < len {
        match bytes[i] {
            b'\'' => {
                let start = i;
                i += 1;
                while i < len && bytes[i] != b'\'' {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
                regions.push(start, i);
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < len {
                    match bytes[i] {
                        // 转义字符（`\"`、`\\` 等）不结束字符串
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                regions.push(start, i.min(len));
            }
            // 引号外的转义字符：被转义的字符不具备语法含义
            b'\\' => {
                let start = i;
                i = (i + 2).min(len);
                regions.push(start, i);
            }
            b'[' if bytes.get(i + 1) == Some(&b'[') => {
                let (pos, closed) = find_pair(bytes, i + 2, b']', b']');
                let end = if closed { pos + 2 } else { len };
                regions.push(i, end);
                i = end;
            }
            b'(' if bytes.get(i + 1) == Some(&b'(') => {
                let (pos, closed) = find_pair(bytes, i + 2, b')', b')');
                let end = if closed { pos + 2 } else { len };
                regions.push(i, end);
                i = end;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') => {
                i = scan_heredoc(command, i, &mut regions);
            }
            _ => i += 1,
        }
    }

    regions
}

// ── 1c: 段首动词判定 ─────────────────────────────────────────────────

/// 危险动词表（沿用旧 `mid_patterns` / `start_patterns` 词集，不增不减）。
const DESTRUCTIVE_VERBS: &[&str] = &[
    "rm", "rmdir", "del", "rd", "clean", "cleanup", "truncate", "dd", "format", "mkfs",
];

/// 命令包装前缀：跳过它们（连同参数）后再判定真正的命令动词。
const COMMAND_PREFIXES: &[&str] = &[
    "sudo", "doas", "env", "nice", "time", "timeout", "nohup", "stdbuf", "setsid", "command",
    "exec", "builtin",
];

/// 命令中是否存在位于“段首动词位置”的危险动词。
fn has_destructive_verb(command: &str) -> bool {
    let regions = scan_data_regions(command);
    split_command_segments(command, &regions)
        .iter()
        .any(|segment| segment_has_destructive_verb(segment))
}

fn segment_has_destructive_verb(segment: &str) -> bool {
    let words = shell_words(segment);
    let mut i = 0;

    while i < words.len() {
        let lower = words[i].to_lowercase();
        if is_env_assignment(&lower) {
            i += 1;
            continue;
        }
        // `command -v/-V` 只查询，不执行后续命令
        if lower == "command" && matches!(words.get(i + 1).map(|w| w.as_str()), Some("-v" | "-V")) {
            return false;
        }
        // `git clean` 是设计 §7 B 明确要求拦截的破坏性子命令
        //（`clean` 不在段首动词位置，需单独识别该惯用写法）
        if lower == "git"
            && words
                .get(i + 1)
                .is_some_and(|w| w.eq_ignore_ascii_case("clean"))
        {
            return true;
        }
        if !COMMAND_PREFIXES.contains(&lower.as_str()) {
            return is_destructive_verb(&lower);
        }
        i = skip_prefix_arguments(&lower, &words, i + 1);
    }
    false
}

/// 按 shell 引号语义切词并去引号。
fn shell_words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut has_word = false;
    let mut chars = segment.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has_word = true;
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    cur.push(c2);
                }
            }
            '"' => {
                has_word = true;
                while let Some(c2) = chars.next() {
                    if c2 == '"' {
                        break;
                    }
                    if c2 == '\\'
                        && let Some(&next) = chars.peek()
                        && matches!(next, '"' | '\\' | '$' | '`')
                    {
                        chars.next();
                        cur.push(next);
                        continue;
                    }
                    cur.push(c2);
                }
            }
            '\\' => {
                has_word = true;
                if let Some(c2) = chars.next() {
                    cur.push(c2);
                }
            }
            c if c.is_whitespace() => {
                if has_word {
                    words.push(std::mem::take(&mut cur));
                    has_word = false;
                }
            }
            _ => {
                has_word = true;
                cur.push(c);
            }
        }
    }
    if has_word {
        words.push(cur);
    }
    words
}

/// `KEY=VALUE` 环境赋值前缀。
fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_destructive_verb(lower: &str) -> bool {
    DESTRUCTIVE_VERBS.contains(&lower) || lower.starts_with("mkfs.")
}

/// 跳过包装前缀自身的参数，返回真正的命令动词位置。
fn skip_prefix_arguments(prefix: &str, words: &[String], mut i: usize) -> usize {
    match prefix {
        "nice" => {
            while i < words.len() {
                match words[i].as_str() {
                    "-n" | "--adjustment" => i += 2,
                    w if w.starts_with('-') => i += 1,
                    _ => break,
                }
            }
        }
        "timeout" => {
            while i < words.len() && words[i].starts_with('-') {
                let takes_value =
                    matches!(words[i].as_str(), "-s" | "--signal" | "-k" | "--kill-after");
                i += if takes_value { 2 } else { 1 };
            }
            // 紧跟的 duration 参数
            if i < words.len() {
                i += 1;
            }
        }
        "env" => {
            while i < words.len() {
                match words[i].as_str() {
                    "--" => {
                        i += 1;
                        break;
                    }
                    "-u" | "--unset" | "-S" | "--split-string" => i += 2,
                    w if w.starts_with('-') => i += 1,
                    w if is_env_assignment(&w.to_lowercase()) => i += 1,
                    _ => break,
                }
            }
        }
        "sudo" | "doas" => {
            const VALUE_OPTS: &[&str] = &[
                "-u", "-g", "-p", "-c", "-C", "-h", "-r", "-t", "-U", "-T", "-D", "-R",
            ];
            while i < words.len() && words[i].starts_with('-') && words[i] != "--" {
                if VALUE_OPTS.contains(&words[i].as_str()) {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i < words.len() && words[i] == "--" {
                i += 1;
            }
        }
        "time" => {
            while i < words.len() && words[i].starts_with('-') {
                let takes_value =
                    matches!(words[i].as_str(), "-f" | "--format" | "-o" | "--output");
                i += if takes_value { 2 } else { 1 };
            }
        }
        "exec" => {
            while i < words.len() {
                match words[i].as_str() {
                    "-a" => i += 2,
                    "-c" | "-l" => i += 1,
                    w if w.starts_with('-') => i += 1,
                    _ => break,
                }
            }
        }
        // command / nohup / setsid / stdbuf / builtin：跳过选项即可
        _ => {
            while i < words.len() && words[i].starts_with('-') {
                i += 1;
            }
        }
    }
    i
}

// ── 1d: 重定向目标判定 ───────────────────────────────────────────────

/// 系统关键路径（沿用旧实现列表）。
const SYSTEM_PATHS: &[&str] = &[
    "/etc/", "/usr/", "/bin/", "/sbin/", "/var/", "/root/", "/boot/", "/dev/", "/proc/", "/sys/",
];

/// 命令中是否存在写入系统关键路径的重定向。
fn has_destructive_redirect(command: &str) -> bool {
    let regions = scan_data_regions(command);
    if regions.unclosed_heredoc {
        return true;
    }
    redirects_are_destructive(command, &regions)
}

fn redirects_are_destructive(command: &str, regions: &DataRegions) -> bool {
    let bytes = command.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if regions.contains(i) {
            i += 1;
            continue;
        }

        let amp_redirect = bytes[i] == b'&' && bytes.get(i + 1) == Some(&b'>');
        if bytes[i] != b'>' && !amp_redirect {
            i += 1;
            continue;
        }

        // 操作符起点（`>` / `>>` / `&>` / `&>>`）
        let mut j = if amp_redirect { i + 1 } else { i };
        j += 1;
        if bytes.get(j) == Some(&b'>') {
            j += 1;
        }

        // `>&` / `>>&` / `&>&` 形态
        if bytes.get(j) == Some(&b'&') {
            let after = j + 1;
            // fd 复制：`>&2`、`2>&1`、`>&-`
            if after < len && bytes[after] == b'-' {
                i = after + 1;
                continue;
            }
            if after < len && bytes[after].is_ascii_digit() {
                let mut m = after;
                while m < len && bytes[m].is_ascii_digit() {
                    m += 1;
                }
                i = m;
                continue;
            }
            // `>&word`：目标从 `&` 之后开始
            let (target, end) = read_redirect_target(command, after);
            if redirect_target_is_dangerous(&target) {
                return true;
            }
            i = end.max(after);
            continue;
        }

        let (target, end) = read_redirect_target(command, j);
        if redirect_target_is_dangerous(&target) {
            return true;
        }
        i = end.max(j);
    }
    false
}

/// 读取重定向目标 token（去引号），返回目标与结束位置。
fn read_redirect_target(command: &str, start: usize) -> (String, usize) {
    let bytes = command.as_bytes();
    let len = bytes.len();
    let mut i = start;

    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= len || is_redirect_target_terminator(bytes[i]) {
        return (String::new(), i);
    }

    let mut out = Vec::new();
    while i < len {
        match bytes[i] {
            b'\'' => {
                i += 1;
                while i < len && bytes[i] != b'\'' {
                    out.push(bytes[i]);
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < len && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 1;
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            }
            b'\\' => {
                i += 1;
                if i < len {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b if is_redirect_target_terminator(b) => break,
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    (String::from_utf8_lossy(&out).into_owned(), i)
}

fn is_redirect_target_terminator(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'&' | b'|' | b';' | b'<' | b'>' | b'(' | b')')
}

/// 按设计 §5.3 判定重定向目标：fd 复制与 `/dev/null` 放行，
/// 系统路径、变量/命令替换、无法解析的目标拦截。
fn redirect_target_is_dangerous(target: &str) -> bool {
    if target.is_empty() {
        // 目标无法解析：保守判危险
        return true;
    }
    if target == "/dev/null" {
        return false;
    }
    let lower = target.to_lowercase();
    if lower.starts_with('$') || lower.starts_with('`') {
        // 变量、命令替换、反引号：保守判危险
        return true;
    }
    SYSTEM_PATHS.iter().any(|p| lower.starts_with(p))
}

fn split_command_segments<'a>(command: &'a str, regions: &DataRegions) -> Vec<&'a str> {
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut seg_start = 0;
    let mut i = 0;

    while i < bytes.len() {
        // 数据区整体归属所在段，不切分
        if regions.contains(i) {
            i += 1;
            continue;
        }
        if let Some(len) = segment_boundary_len(command, i) {
            segments.push(&command[seg_start..i]);
            i += len;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    segments.push(&command[seg_start..]);
    segments
}

/// 若 `i` 处是命令段边界，返回边界字节数。
fn segment_boundary_len(command: &str, i: usize) -> Option<usize> {
    let bytes = command.as_bytes();
    let next = bytes.get(i + 1).copied();
    match bytes[i] {
        b'&' if next == Some(b'&') => Some(2),
        b'|' if matches!(next, Some(b'|') | Some(b'&')) => Some(2),
        b'|' | b';' | b'\n' | b'(' | b'{' | b'`' => Some(1),
        b'$' if next == Some(b'(') => Some(2),
        b'-' => exec_boundary_len(bytes, i),
        _ => None,
    }
}

/// find 的 `-exec` / `-execdir` 之后是新命令段。
fn exec_boundary_len(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_char(bytes[i - 1]) {
        return None;
    }
    for token in ["-execdir", "-exec"] {
        let end = i + token.len();
        if bytes.get(i..end) == Some(token.as_bytes())
            && (end >= bytes.len() || !is_word_char(bytes[end]))
        {
            return Some(token.len());
        }
    }
    None
}

/// 查找成对分隔符 `(a, b)`，返回第二个字符的位置与是否找到。
fn find_pair(bytes: &[u8], from: usize, a: u8, b: u8) -> (usize, bool) {
    let mut j = from;
    while j + 1 < bytes.len() {
        if bytes[j] == a && bytes[j + 1] == b {
            return (j, true);
        }
        j += 1;
    }
    (bytes.len(), false)
}

/// 处理 `<<` / `<<-` / `<<<`：heredoc 正文标记为数据区。
/// 返回继续扫描的位置；未闭合 heredoc 置 `unclosed_heredoc`。
fn scan_heredoc(command: &str, start: usize, regions: &mut DataRegions) -> usize {
    let bytes = command.as_bytes();
    let len = bytes.len();
    let mut j = start + 2;

    // here-string（`<<<`）没有正文；其后的单词仍按普通语法扫描
    if bytes.get(j) == Some(&b'<') {
        return start + 3;
    }

    // `<<-`：正文与定界符行的前导 tab 会被忽略
    let strip_tabs = bytes.get(j) == Some(&b'-');
    if strip_tabs {
        j += 1;
    }

    while matches!(bytes.get(j), Some(&b' ') | Some(&b'\t')) {
        j += 1;
    }

    // 提取定界符（可带引号，引号不参与比较）
    let mut delimiter = Vec::new();
    match bytes.get(j).copied() {
        Some(b'\'') => {
            j += 1;
            while j < len && bytes[j] != b'\'' {
                delimiter.push(bytes[j]);
                j += 1;
            }
            if j < len {
                j += 1;
            }
        }
        Some(b'"') => {
            j += 1;
            while j < len && bytes[j] != b'"' {
                if bytes[j] == b'\\' && j + 1 < len {
                    j += 1;
                }
                delimiter.push(bytes[j]);
                j += 1;
            }
            if j < len {
                j += 1;
            }
        }
        _ => {
            while j < len && !bytes[j].is_ascii_whitespace() {
                delimiter.push(bytes[j]);
                j += 1;
            }
        }
    }

    if delimiter.is_empty() {
        return j.max(start + 2);
    }
    let delimiter = String::from_utf8_lossy(&delimiter);

    // 跳过定界符所在行的剩余部分，正文从下一行开始
    while j < len && bytes[j] != b'\n' {
        j += 1;
    }
    if j >= len {
        return len;
    }
    let body_start = j + 1;

    let mut line_start = body_start;
    while line_start <= len {
        let line_end = command[line_start..]
            .find('\n')
            .map(|p| line_start + p)
            .unwrap_or(len);
        let line = &command[line_start..line_end];
        let candidate = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        if candidate == delimiter {
            regions.push(body_start, line_start);
            return line_end.min(len);
        }
        if line_end >= len {
            break;
        }
        line_start = line_end + 1;
    }

    // 未闭合：正文全部标记为数据，上层保守判危险
    regions.push(body_start, len);
    regions.unclosed_heredoc = true;
    len
}

/// 词边界匹配：b 必须作为独立单词出现（前后是串首/串尾或非词字符），
/// 这样 "node" 能命中 `node && ...` / `node; ...`，但不误伤 node_modules、nodemon。
fn is_command_word(lower: &str, b: &str) -> bool {
    let bytes = lower.as_bytes();
    let b_bytes = b.as_bytes();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(b) {
        let abs = start + rel;
        let before_ok = abs == 0 || !is_word_char(bytes[abs - 1]);
        let after_pos = abs + b_bytes.len();
        let after_ok = after_pos >= bytes.len() || !is_word_char(bytes[after_pos]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
#[path = "bash_tests.rs"]
mod tests;
