// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod port;

use std::sync::Mutex;
use tauri::Manager;

/// Shared state: the port daemon is listening on, and the daemon child process.
struct AppState {
    server_url: String,
    child: Mutex<Option<std::process::Child>>,
}

#[tauri::command]
fn get_server_url(state: tauri::State<AppState>) -> String {
    state.server_url.clone()
}

/// Only http/https URLs may be handed to the system browser.
fn is_allowed_download_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Open the update download page in the user's default browser.
#[tauri::command]
fn open_download_url(url: String) -> Result<(), String> {
    if !is_allowed_download_url(&url) {
        return Err("仅支持 http/https 链接".to_string());
    }
    tauri_plugin_opener::open_url(&url, None::<&str>).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![get_server_url, open_download_url])
        .setup(|app| {
            // 1. Find available ports. The HTTP port starts at 8080; the gRPC
            //    port starts at 50051. Both must be free — leftover daemons
            //    holding the fixed gRPC default would otherwise make the
            //    spawned daemon fail to serve.
            let port = port::find_available_port(8080, 10).expect("Failed to find available port");
            let grpc_port =
                port::find_available_port(50051, 10).expect("Failed to find available gRPC port");

            // 2. Spawn daemon (release mode locates bundled binaries via the
            //    Tauri resource dir; dev mode uses the cargo target dir)
            let resource_dir = app.path().resource_dir().ok();
            let child = daemon::spawn_daemon(port, grpc_port, resource_dir.as_deref())
                .expect("Failed to spawn visp-daemon");

            let server_url = format!("http://127.0.0.1:{port}");

            // 3. Wait for daemon to be ready
            let ready = tauri::async_runtime::block_on(async {
                daemon::wait_for_ready(&server_url, 15).await
            });

            if !ready {
                eprintln!("visp-daemon failed to start within 15 seconds");
                std::process::exit(1);
            }

            // 4. Store state
            app.manage(AppState {
                server_url,
                child: Mutex::new(Some(child)),
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                let state = window.app_handle().try_state::<AppState>();
                if let Some(state) = state {
                    let mut child_guard = state.child.lock().unwrap();
                    if let Some(mut child) = child_guard.take() {
                        daemon::kill_daemon(&mut child);
                    }
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building visp-desktop")
        .run(|app_handle, event| {
            // Last-resort cleanup: if the app exits for any reason
            // (including crash recovery), try to kill the daemon.
            if let tauri::RunEvent::Exit = event {
                let state = app_handle.try_state::<AppState>();
                if let Some(state) = state {
                    let mut child_guard = state.child.lock().unwrap();
                    if let Some(mut child) = child_guard.take() {
                        daemon::kill_daemon(&mut child);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::is_allowed_download_url;

    #[test]
    fn whitelist_allows_http_https() {
        assert!(is_allowed_download_url("http://example.com/dl"));
        assert!(is_allowed_download_url("https://example.com/dl"));
        assert!(is_allowed_download_url("HTTPS://example.com/dl"));
    }

    #[test]
    fn whitelist_rejects_other_schemes() {
        assert!(!is_allowed_download_url("file:///etc/passwd"));
        assert!(!is_allowed_download_url("javascript:alert(1)"));
        assert!(!is_allowed_download_url("example.com"));
    }
}
