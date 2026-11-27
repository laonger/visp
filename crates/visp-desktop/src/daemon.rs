use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Resolve the path to the visp-daemon binary.
///
/// - Dev mode: relative to CARGO_MANIFEST_DIR, find workspace target/debug/visp-daemon
/// - Release mode: use Tauri's resource_dir() to locate bundled binary
pub fn resolve_daemon_binary() -> Result<PathBuf, String> {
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
        let binary = target_dir.join("debug/visp-daemon");
        if binary.exists() {
            Ok(binary)
        } else {
            Err(format!(
                "visp-daemon binary not found at {}. Run `cargo build -p visp-daemon` first.",
                binary.display()
            ))
        }
    } else {
        // Release mode: use Tauri resource_dir
        // The binary is bundled as a resource in binaries/visp-daemon
        // In Tauri v2, resource paths are resolved via app_handle.path()
        // For now, fallback to relative path from the executable
        let exe_dir = std::env::current_exe()
            .map_err(|e| format!("Cannot find current exe: {e}"))?
            .parent()
            .ok_or("Cannot find exe parent dir")?
            .to_path_buf();
        Ok(exe_dir.join("binaries").join("visp-daemon"))
    }
}

/// Build the command-line arguments for visp-daemon.
fn build_daemon_args(port: u16) -> Vec<String> {
    vec!["--http-addr".to_string(), format!("127.0.0.1:{port}")]
}

/// Spawn the visp-daemon subprocess with the given HTTP port.
pub fn spawn_daemon(port: u16) -> Result<Child, String> {
    let binary = resolve_daemon_binary()?;
    let args = build_daemon_args(port);

    tracing::info!(?binary, ?args, "spawning visp-daemon");

    let mut cmd = Command::new(&binary);
    cmd.args(&args);

    // Set working directory to current dir (daemon loads config from cwd)
    cmd.current_dir(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    if cfg!(debug_assertions) {
        // Dev mode: inherit stdout/stderr for debugging
        cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    } else {
        // Release mode: pipe to log file
        let home_dir = dirs::data_dir()
            .or_else(|| std::env::temp_dir().into())
            .ok_or("Cannot resolve log dir")?;
        let log_dir = home_dir.join("com.visp.desktop").join("logs");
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

    cmd.spawn()
        .map_err(|e| format!("Failed to spawn visp-daemon: {e}"))
}

/// Poll the daemon's /api/health endpoint until it responds or timeout.
pub async fn wait_for_ready(server_url: &str, timeout_secs: u64) -> bool {
    let health_url = format!("{server_url}/api/health");
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();

    while Instant::now() < deadline {
        if let Ok(resp) = client.get(&health_url).send().await {
            if resp.status().is_success() {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

/// Kill the daemon subprocess.
///
/// - Unix: SIGTERM -> wait 5s -> SIGKILL
/// - Windows: taskkill /PID {pid} /T /F (tree kill)
#[cfg(unix)]
pub fn kill_daemon(child: &mut Child) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    use std::thread;

    let pid = child.id() as i32;

    // 1. Send SIGTERM
    let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);

    // 2. Wait up to 5 seconds for graceful exit
    for _ in 0..50 {
        match child.try_wait() {
            Ok(Some(_)) => return, // Exited
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => return, // Error, already dead
        }
    }

    // 3. Still alive, send SIGKILL
    let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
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
    fn test_build_daemon_args() {
        let args = build_daemon_args(9090);
        assert_eq!(args, vec!["--http-addr", "127.0.0.1:9090"]);
    }

    #[test]
    fn test_wait_for_ready_success() {
        // Start a minimal HTTP server that returns 200
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");

        // Spawn a thread that accepts one connection and returns HTTP 200
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::Write;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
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
