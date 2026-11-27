use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn executable_path(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        path.with_extension("exe")
    } else {
        path
    }
}

/// Resolve the path to the visp-daemon binary.
///
/// - Dev mode: relative to CARGO_MANIFEST_DIR, find workspace target/debug/visp-daemon
/// - Release mode: use the Tauri resource dir (bundled binary under Resources/binaries/)
pub fn resolve_daemon_binary(resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        // Dev mode: find the visp-daemon binary in the cargo target directory.
        // Try CARGO_TARGET_DIR env var first, then cargo metadata, then
        // fallback to workspace's default `target/` directory.
        let target_dir = std::env::var("CARGO_TARGET_DIR")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                // Query cargo metadata for the actual target directory
                std::process::Command::new("cargo")
                    .args(["metadata", "--format-version", "1"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
                    .and_then(|m| {
                        m.get("target_directory")
                            .and_then(|v| v.as_str())
                            .map(PathBuf::from)
                    })
            })
            .unwrap_or_else(|| {
                let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
                manifest_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .map(|root| root.join("target"))
                    .unwrap_or_else(|| PathBuf::from("target"))
            });
        let binary = executable_path(target_dir.join("debug/visp-daemon"));
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!(
                "visp-daemon binary not found at {}. Run `cargo build -p visp-daemon` first.",
                binary.display()
            ))
        }
    } else {
        // Release mode: the daemon binary is bundled under Resources/binaries/.
        let resource_dir = resource_dir.ok_or("no resource dir in release mode")?;
        let binary = executable_path(resource_dir.join("binaries").join("visp-daemon"));
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!(
                "visp-daemon binary not found at {}",
                binary.display()
            ))
        }
    }
}

/// Resolve the path to the `run_home` configuration directory.
///
/// - Dev mode: workspace source directory `visp-web/run_home`.
/// - Release mode: bundled Tauri resource `Resources/run_home`.
pub fn resolve_run_home_dir(resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let run_home = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .map(|root| root.join("visp-web").join("run_home"))
            .ok_or("Cannot resolve run_home directory")?;
        if !run_home.exists() {
            return Err(format!(
                "run_home directory not found at {}. Expected visp-web/run_home in workspace root.",
                run_home.display()
            ));
        }
        Ok(run_home)
    } else {
        // Release mode: bundled as a Tauri resource.
        let resource_dir = resource_dir.ok_or("no resource dir in release mode")?;
        let run_home = resource_dir.join("run_home");
        if !run_home.exists() {
            return Err(format!(
                "run_home directory not found at {}.",
                run_home.display()
            ));
        }
        Ok(run_home)
    }
}

/// Return a writable per-user config directory for the daemon.
///
/// The checked-in/bundled `run_home` directory is a read-only template. Copy
/// it into the user's config directory before starting the daemon in both
/// development and bundled builds, so development never mutates the source
/// tree and installed apps never write into their resource directory.
pub fn resolve_config_dir(resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    let template = resolve_run_home_dir(resource_dir)?;
    let config_root = dirs::config_dir()
        .ok_or("Cannot resolve the platform config directory")?
        .join("visp");
    copy_missing_files(&template, &config_root)
        .map_err(|e| format!("Failed to initialize user config directory: {e}"))?;
    Ok(config_root)
}

fn copy_missing_files(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_missing_files(&source_path, &destination_path)?;
        } else if !destination_path.exists() {
            std::fs::copy(source_path, destination_path)?;
        }
    }
    Ok(())
}

/// Resolve the path to the monty worker binary (run_python tool's sandbox
/// interpreter).
///
/// - Dev mode: `crates/visp-desktop/binaries/monty` (build.rs installs it)
/// - Release mode: use the Tauri resource dir (bundled binary under Resources/binaries/)
/// - Windows: the binary is `monty.exe` (build.rs names it with `.exe`)
pub fn resolve_monty_binary(resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "monty.exe" } else { "monty" };
    if cfg!(debug_assertions) {
        // Dev mode: build.rs ensures the monty binary lives in binaries/.
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let binary = executable_path(manifest_dir.join("binaries").join("monty"));
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!(
                "monty binary not found at {}. Run `cargo build -p visp-desktop` first.",
                binary.display()
            ))
        }
    } else {
        // Release mode: the monty binary is bundled under Resources/binaries/.
        let resource_dir = resource_dir.ok_or("no resource dir in release mode")?;
        let binary = executable_path(resource_dir.join("binaries").join("monty"));
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!("monty binary not found at {}", binary.display()))
        }
    }
}

/// Resolve the path to the esbuild binary (run_esbuild tool's JS bundler).
///
/// - Dev mode: `crates/visp-desktop/binaries/esbuild` (build.rs downloads it)
/// - Release mode: use the Tauri resource dir (bundled binary under Resources/binaries/)
/// - Windows: the binary is `esbuild.exe` (build.rs names it with `.exe`)
pub fn resolve_esbuild_binary(resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "esbuild.exe"
    } else {
        "esbuild"
    };
    if cfg!(debug_assertions) {
        // Dev mode: build.rs ensures the esbuild binary lives in binaries/.
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let binary = manifest_dir.join("binaries").join(name);
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!(
                "esbuild binary not found at {}. Run `cargo build -p visp-desktop` first.",
                binary.display()
            ))
        }
    } else {
        // Release mode: the esbuild binary is bundled under Resources/binaries/.
        let resource_dir = resource_dir.ok_or("no resource dir in release mode")?;
        let binary = resource_dir.join("binaries").join(name);
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!("esbuild binary not found at {}", binary.display()))
        }
    }
}

/// Build the command-line arguments for visp-daemon.
///
/// `grpc_port` is passed as `--listen-addr` so leftover daemons holding the
/// default gRPC port (50051) can't make the spawned daemon fail to serve.
fn build_daemon_args(
    port: u16,
    grpc_port: u16,
    config_dir: Option<&Path>,
    monty_bin: Option<&Path>,
    esbuild_bin: Option<&Path>,
) -> Vec<String> {
    let mut args = vec![
        "--http-addr".to_string(),
        format!("127.0.0.1:{port}"),
        "--listen-addr".to_string(),
        format!("[::1]:{grpc_port}"),
    ];
    if let Some(dir) = config_dir {
        args.push("--config-dir".to_string());
        args.push(dir.to_string_lossy().to_string());
    }
    if let Some(bin) = monty_bin {
        args.push("--monty-bin".to_string());
        args.push(bin.to_string_lossy().to_string());
    }
    if let Some(bin) = esbuild_bin {
        args.push("--esbuild-bin".to_string());
        args.push(bin.to_string_lossy().to_string());
    }
    args
}

/// Spawn the visp-daemon subprocess with the given HTTP and gRPC ports.
pub fn spawn_daemon(
    port: u16,
    grpc_port: u16,
    resource_dir: Option<&Path>,
) -> Result<Child, String> {
    let binary = resolve_daemon_binary(resource_dir)?;

    // Prepare the writable user config directory and pass it as --config-dir
    // so the daemon uses it as the highest-priority config directory.
    let config_dir = resolve_config_dir(resource_dir)
        .map_err(|e| {
            tracing::warn!("Failed to resolve user config dir, falling back to default: {e}");
            e
        })
        .ok();
    // Resolve the monty worker binary and pass it as --monty-bin so the
    // daemon's run_python tool can find the sandbox interpreter.
    let monty_bin = resolve_monty_binary(resource_dir)
        .map_err(|e| {
            tracing::warn!("Failed to resolve monty binary, run_python tool unavailable: {e}");
            e
        })
        .ok();
    // Resolve the esbuild binary and pass it as --esbuild-bin so the daemon's
    // run_esbuild tool can find the JS bundler.
    let esbuild_bin = resolve_esbuild_binary(resource_dir)
        .map_err(|e| {
            tracing::warn!("Failed to resolve esbuild binary, run_esbuild tool unavailable: {e}");
            e
        })
        .ok();
    let args = build_daemon_args(
        port,
        grpc_port,
        config_dir.as_deref(),
        monty_bin.as_deref(),
        esbuild_bin.as_deref(),
    );

    tracing::info!(?binary, ?args, "spawning visp-daemon");

    let mut cmd = Command::new(&binary);
    cmd.args(&args);

    // Set working directory to current dir (daemon loads config from cwd)
    cmd.current_dir(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // Keep mutable daemon data outside the bundled resource directory. This
    // covers SQLite sessions, logs, and image cache on Windows and desktop
    // installs on other platforms.
    if let Some(data_dir) = dirs::data_local_dir().map(|dir| dir.join("visp")) {
        cmd.env("VISP_DATA_DIR", data_dir);
    }

    if cfg!(debug_assertions) {
        // Dev mode: inherit stdout/stderr for debugging
        cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    } else {
        // Release mode: pipe to log file
        let data_dir = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
        let log_dir = data_dir.join("visp").join("logs");
        std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
        let log_path = log_dir.join("visp-daemon.log");
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .map_err(|e| format!("Failed to open log file {}: {e}", log_path.display()))?;
        let err_file = log_file.try_clone().map_err(|e| e.to_string())?;
        cmd.stdout(Stdio::from(log_file))
            .stderr(Stdio::from(err_file));
    }

    // Create a new process group so we can kill the daemon and all its
    // children (MCP stdio servers, etc.) as a unit on exit.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let creation_flags = if cfg!(debug_assertions) {
            CREATE_NEW_PROCESS_GROUP
        } else {
            CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        };
        cmd.creation_flags(creation_flags);
    }

    cmd.spawn()
        .map_err(|e| format!("Failed to spawn visp-daemon: {e}"))
}

/// Poll the daemon's /api/health endpoint until it responds or timeout.
pub async fn wait_for_ready(server_url: &str, timeout_secs: u64) -> bool {
    let health_url = format!("{server_url}/api/health");
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    // no_proxy: health 目标是本地 daemon，绝不能走系统代理（代理会拦截
    // 本地请求导致 desktop 误判 daemon 未就绪）。
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .no_proxy()
        .build()
        .unwrap();

    while Instant::now() < deadline {
        if let Ok(resp) = client.get(&health_url).send().await
            && resp.status().is_success()
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

/// Kill the daemon subprocess and its entire process group.
///
/// - Unix: SIGTERM to daemon -> wait 5s -> SIGKILL to entire process group
/// - Windows: taskkill /PID {pid} /T /F (tree kill)
#[cfg(unix)]
pub fn kill_daemon(child: &mut Child) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    use std::thread;

    let pid = child.id() as i32;

    // 1. Send SIGTERM to the daemon only (allows graceful shutdown of MCP children)
    let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);

    // 2. Wait up to 5 seconds for graceful exit
    for _ in 0..50 {
        match child.try_wait() {
            Ok(Some(_)) => break, // Daemon exited
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break, // Already dead
        }
    }

    // 3. Send SIGKILL to the entire process group to clean up the daemon
    //    and any orphaned children (MCP stdio servers, etc.).
    //    Using -pid targets the process group whose leader has PGID == pid.
    let _ = kill(Pid::from_raw(-pid), Signal::SIGKILL);
    let _ = child.wait();
}

/// Kill the daemon subprocess (Windows).
#[cfg(windows)]
pub fn kill_daemon(child: &mut Child) {
    let pid = child.id();

    // Tree kill: taskkill /PID {pid} /T /F
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_daemon_args_no_config_dir() {
        let args = build_daemon_args(9090, 50051, None, None, None);
        assert_eq!(
            args,
            vec![
                "--http-addr",
                "127.0.0.1:9090",
                "--listen-addr",
                "[::1]:50051"
            ]
        );
    }

    #[test]
    fn test_build_daemon_args_with_config_dir() {
        let config_dir = std::path::Path::new("/custom/config");
        let args = build_daemon_args(9090, 50051, Some(config_dir), None, None);
        assert_eq!(
            args,
            vec![
                "--http-addr",
                "127.0.0.1:9090",
                "--listen-addr",
                "[::1]:50051",
                "--config-dir",
                "/custom/config"
            ]
        );
    }

    #[test]
    fn test_build_daemon_args_with_monty_bin() {
        let monty_bin = std::path::Path::new("/opt/monty");
        let args = build_daemon_args(9090, 50051, None, Some(monty_bin), None);
        assert_eq!(
            args,
            vec![
                "--http-addr",
                "127.0.0.1:9090",
                "--listen-addr",
                "[::1]:50051",
                "--monty-bin",
                "/opt/monty"
            ]
        );
    }

    #[test]
    fn test_build_daemon_args_with_esbuild_bin() {
        let esbuild_bin = std::path::Path::new("/opt/esbuild");
        let args = build_daemon_args(9090, 50051, None, None, Some(esbuild_bin));
        assert_eq!(
            args,
            vec![
                "--http-addr",
                "127.0.0.1:9090",
                "--listen-addr",
                "[::1]:50051",
                "--esbuild-bin",
                "/opt/esbuild"
            ]
        );
    }

    #[test]
    fn test_wait_for_ready_success() {
        // Start a minimal HTTP server that returns 200
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");

        // Accept in a loop: wait_for_ready polls repeatedly, and each poll
        // opens a new connection. Read the request first, then reply —
        // answering before the request arrives makes hyper report
        // UnexpectedMessage.
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming() {
                match stream {
                    Ok(mut s) => {
                        let mut buf = [0u8; 4096];
                        let _ = s.read(&mut buf);
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}",
                        );
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                    Err(_) => break,
                }
            }
        });

        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(async { wait_for_ready(&url, 3).await });
        assert!(result);
    }

    #[test]
    fn test_wait_for_ready_timeout() {
        // No server listening on this port, should timeout
        let url = "http://127.0.0.1:1";
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(async { wait_for_ready(url, 1).await });
        assert!(!result);
    }
}
