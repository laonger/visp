use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;

use crate::http::AppState;

/// WebSocket 升级处理。将在 step 3a 中完整实现。
pub async fn ws_handler(ws: WebSocketUpgrade, State(_state): State<AppState>) -> Response {
    ws.on_upgrade(handle_connection)
}

/// WS 连接处理逻辑 - 将在 step 3a 中完整实现
async fn handle_connection(_socket: WebSocket) {
    // TODO: step 3a
}
