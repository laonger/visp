use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tracing::{info, warn};

use crate::http::AppState;
use crate::http::ws::protocol::WsClientMessage;

/// WebSocket 升级处理
pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_connection(socket, state))
}

/// WS 连接处理：inbound (client -> orchestrator) + outbound (EventHub -> client)
async fn handle_connection(mut socket: WebSocket, state: AppState) {
    // Subscribe to EventHub for outbound events
    let (conn_id, mut event_rx) = state.event_hub.subscribe().await;
    info!(conn_id, "WS client connected");

    let inbound_state = state.clone();

    loop {
        tokio::select! {
            // Outbound: EventHub event -> WS
            event = event_rx.recv() => {
                let Some(event) = event else { break };
                let json = match serde_json::to_string(&event) {
                    Ok(j) => j,
                    Err(e) => {
                        warn!(error = %e, "failed to serialize SerializableAgentEvent");
                        continue;
                    }
                };
                if socket.send(Message::Text(json.into())).await.is_err() {
                    break;
                }
            }
            // Inbound: WS message -> handle
            msg = socket.recv() => {
                let Some(msg_result) = msg else { break };
                let text = match msg_result {
                    Ok(Message::Text(t)) => t.to_string(),
                    Ok(Message::Close(_)) => break,
                    Ok(_) => continue,
                    Err(e) => {
                        warn!(error = %e, "WS receive error");
                        break;
                    }
                };

                let client_msg: WsClientMessage = match serde_json::from_str(&text) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!(error = %e, "failed to parse WS client message");
                        continue;
                    }
                };

                handle_client_message(&inbound_state, client_msg).await;
            }
        }
    }

    // Cleanup
    state.event_hub.unsubscribe(conn_id).await;
    info!(conn_id, "WS client disconnected");
}

/// Process a client message
async fn handle_client_message(state: &AppState, msg: WsClientMessage) {
    use visp_agent::orchestrator::ClientMessage;

    match msg {
        WsClientMessage::UserInput {
            text,
            session_id,
            request_id: _,
        } => {
            let _ = state
                .client_tx
                .send(ClientMessage::UserInput { session_id, text })
                .await;
        }

        WsClientMessage::Cancel { session_id } => {
            info!(%session_id, "cancel received via WS");
            // Cancel the agent's token directly
            state.session_mgr.cancel_agent(&session_id);
            // Also notify the orchestrator
            let _ = state
                .client_tx
                .send(ClientMessage::Cancel { session_id })
                .await;
        }

        WsClientMessage::UserResponse {
            query_id,
            selected_index,
            text,
        } => {
            let text = text.unwrap_or_default();
            let result = visp_core::agent::UserQueryResult {
                selected_index,
                text: text.clone(),
            };
            if let Some(respond) = state.pending_queries.lock().unwrap().remove(&query_id) {
                let _ = respond.try_send(result);
            } else {
                let _ = state
                    .client_tx
                    .send(ClientMessage::UserQueryResponse {
                        query_id,
                        selected_index,
                        text,
                    })
                    .await;
            }
        }

        WsClientMessage::CaptureResponse {
            request_id,
            path,
            error,
        } => {
            if let Some(respond) = state.pending_captures.lock().unwrap().remove(&request_id) {
                let result = match error {
                    Some(e) => Err(e),
                    None if path.is_empty() => Err("前端未返回有效截图路径".to_string()),
                    None => Ok(path),
                };
                let _ = respond.try_send(result);
            } else {
                warn!(%request_id, "capture_response for unknown request_id");
            }
        }

        WsClientMessage::ConfigUpdate { session_id, config } => {
            if let Ok(session) = state.session_mgr.get(&session_id) {
                let mut new_config = session.config.clone();
                if let Some(model_key) = config.model_key {
                    new_config.model_key = Some(model_key);
                }
                if let Some(temperature) = config.temperature {
                    new_config.temperature = temperature;
                }
                let _ = state.session_mgr.update_config(&session_id, new_config);
            }
        }

        WsClientMessage::JoinSession { session_id } => {
            info!(
                session_id,
                "join_session requested (replay not yet implemented)"
            );
        }
    }
}
