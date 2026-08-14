use std::path::Path as StdPath;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::SinkExt;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::http::AppState;

/// Serve a static file from the session's project directory for game preview.
///
/// GET /api/sessions/:session_id/preview/*path
///
/// The path is relative to the session's `project_path`. Only files within
/// the project directory are served (path traversal is blocked).
pub async fn preview_file(
    State(state): State<AppState>,
    Path((session_id, file_path)): Path<(String, String)>,
) -> Result<Response, (StatusCode, String)> {
    // Look up the session to get its project_path
    let session = state
        .session_mgr
        .get(&session_id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    let project_path = session.project_path.clone();
    drop(session);

    // Resolve the requested file path relative to project_path
    let requested = if file_path.is_empty() || file_path == "/" {
        project_path.join("index.html")
    } else {
        // Strip leading slashes
        let clean = file_path.trim_start_matches('/');
        project_path.join(clean)
    };

    // Canonicalize and verify the path is within project_path (prevent traversal)
    let canon_project = project_path
        .canonicalize()
        .map_err(|_| (StatusCode::NOT_FOUND, "project path not found".into()))?;
    let canon_requested = requested
        .canonicalize()
        .map_err(|_| (StatusCode::NOT_FOUND, "file not found".into()))?;

    if !canon_requested.starts_with(&canon_project) {
        return Err((
            StatusCode::FORBIDDEN,
            "path outside project directory".into(),
        ));
    }

    if !canon_requested.is_file() {
        return Err((StatusCode::NOT_FOUND, "file not found".into()));
    }

    // Read file content
    let content = tokio::fs::read(&canon_requested).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to read file".into(),
        )
    })?;

    // Determine content type
    let content_type = mime_type(&canon_requested);

    // Build response
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        content,
    )
        .into_response())
}

/// Simple MIME type mapping based on file extension.
fn mime_type(path: &StdPath) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("wasm") => "application/wasm",
        Some("glb") | Some("gltf") => "model/gltf-binary",
        Some("bin") => "application/octet-stream",
        _ => "application/octet-stream",
    }
}

/// WebSocket endpoint for live file watching.
///
/// GET /api/sessions/:session_id/preview/watch  (WebSocket upgrade)
///
/// Watches the session's project directory recursively. When any file
/// changes (create/modify/delete), sends a JSON message to the client:
/// `{"type":"file_changed","path":"<relative_path>"}`
pub async fn preview_watch(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Response {
    ws.on_upgrade(move |socket| watch_loop(socket, state, session_id))
}

async fn watch_loop(mut socket: WebSocket, state: AppState, session_id: String) {
    // Look up session to get project_path
    let session = match state.session_mgr.get(&session_id) {
        Ok(s) => s,
        Err(e) => {
            let _ = socket
                .send(WsMessage::Text(
                    format!(r#"{{"type":"error","message":"session not found: {e}"}}"#).into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };
    let project_path = session.project_path.clone();
    drop(session);

    // Channel for forwarding notify events to the async loop
    let (tx, mut rx) = mpsc::channel::<notify::Result<notify::Event>>(64);

    // Create the watcher
    let mut watcher = match RecommendedWatcher::new(
        move |res| {
            // This closure runs on the notify worker thread.
            // We use blocking_send to avoid blocking; if the channel is full,
            // we just drop the event.
            let _ = tx.blocking_send(res);
        },
        notify::Config::default(),
    ) {
        Ok(w) => w,
        Err(e) => {
            let _ = socket
                .send(WsMessage::Text(
                    format!(r#"{{"type":"error","message":"watcher init failed: {e}"}}"#).into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };

    // Watch the project directory recursively
    if let Err(e) = watcher.watch(&project_path, RecursiveMode::Recursive) {
        let _ = socket
            .send(WsMessage::Text(
                format!(r#"{{"type":"error","message":"watch failed: {e}"}}"#).into(),
            ))
            .await;
        let _ = socket.close().await;
        return;
    }

    // Debounce: collect events over a short window, then send one reload signal.
    // This prevents rapid-fire reloads when many files change at once.
    let debounce = std::time::Duration::from_millis(300);

    while let Some(res) = rx.recv().await {
        match res {
            Ok(event) => {
                // Only care about content changes (create/modify), not access/metadata-only
                let relevant = matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                );
                if !relevant {
                    continue;
                }

                // Get the relative path of the first changed path
                let rel_path = event
                    .paths
                    .first()
                    .and_then(|p| p.strip_prefix(&project_path).ok())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();

                let msg = format!(r#"{{"type":"file_changed","path":"{rel_path}"}}"#);

                // Send the message; if send fails, client disconnected
                if socket.send(WsMessage::Text(msg.into())).await.is_err() {
                    break;
                }

                // Drain any queued events (debounce)
                let _ = tokio::time::timeout(debounce, rx.recv()).await;
                while rx.try_recv().is_ok() {}
            }
            Err(e) => {
                let _ = socket
                    .send(WsMessage::Text(
                        format!(r#"{{"type":"error","message":"watch error: {e}"}}"#).into(),
                    ))
                    .await;
            }
        }
    }

    let _ = socket.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_markdown_and_txt() {
        assert!(mime_type(StdPath::new("x.md")).contains("text/markdown"));
        assert!(mime_type(StdPath::new("x.markdown")).contains("text/markdown"));
        assert!(mime_type(StdPath::new("x.txt")).contains("text/plain"));
    }

    #[test]
    fn mime_regression() {
        assert!(mime_type(StdPath::new("x.html")).contains("text/html"));
        assert_eq!(mime_type(StdPath::new("x.js")), "text/javascript");
        assert_eq!(mime_type(StdPath::new("x.json")), "application/json");
        assert_eq!(mime_type(StdPath::new("x.png")), "image/png");
    }
}
