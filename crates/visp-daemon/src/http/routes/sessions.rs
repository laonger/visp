use std::path::PathBuf;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;

use crate::http::AppState;
use crate::http::dto::{ChildSessionDto, MessageDto, SessionDto};

pub async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionDto>>, (StatusCode, String)> {
    let sessions = state
        .session_mgr
        .list()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let dtos = sessions.iter().map(|s| session_to_dto(s, &state)).collect();
    Ok(Json(dtos))
}

#[derive(Deserialize)]
pub struct CreateSessionBody {
    pub project_path: String,
    pub model_key: Option<String>,
}

pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreateSessionBody>,
) -> Result<(StatusCode, Json<SessionDto>), (StatusCode, String)> {
    let project_path = PathBuf::from(&body.project_path);

    // Build LlmConfig from model_key or default
    let config = build_llm_config(&state, body.model_key.as_deref());

    let session = state
        .session_mgr
        .create(&project_path, config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok((StatusCode::CREATED, Json(session_to_dto(&session, &state))))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionDto>, (StatusCode, String)> {
    let session = state
        .session_mgr
        .get(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(session_to_dto(&session, &state)))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .session_mgr
        .delete(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::OK)
}

pub async fn messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<MessageDto>>, (StatusCode, String)> {
    let msgs = state
        .session_mgr
        .get_messages(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    let dtos = msgs.iter().map(message_to_dto).collect();
    Ok(Json(dtos))
}

/// GET /sessions/:id/children - 返回子会话列表（含消息），用于恢复 agent block 历史。
pub async fn children(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<ChildSessionDto>>, (StatusCode, String)> {
    let children = state
        .session_mgr
        .list_child_sessions(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let dtos = children
        .iter()
        .map(|child| {
            let msgs = state
                .session_mgr
                .get_messages(&child.id)
                .unwrap_or_default();
            ChildSessionDto {
                session_id: child.id.clone(),
                agent_name: child.agent_name.clone(),
                messages: msgs.iter().map(message_to_dto).collect(),
            }
        })
        .collect();
    Ok(Json(dtos))
}

fn message_to_dto(msg: &visp_core::message::Message) -> MessageDto {
    use visp_core::message::MessageType;
    let kind = match msg.kind {
        MessageType::Text => "text",
        MessageType::Thinking => "thinking",
        MessageType::ToolCall => "tool_call",
        MessageType::ToolResult => "tool_result",
        MessageType::Error => "error",
        MessageType::Status => "status",
        MessageType::System => "system",
        MessageType::User => "user",
    };
    let role = match msg.role {
        visp_core::message::Role::System => "system",
        visp_core::message::Role::User => "user",
        visp_core::message::Role::Assistant => "assistant",
        visp_core::message::Role::Tool => "tool",
    };
    MessageDto {
        role: role.to_string(),
        kind: kind.to_string(),
        content: msg.content.clone(),
        tool_call_id: msg.tool_call_id.clone(),
        tool_calls: msg
            .tool_calls
            .as_ref()
            .map(|calls| serde_json::to_string(calls).unwrap_or_default()),
        tool_result_is_error: msg.tool_result_is_error,
    }
}

fn session_to_dto(session: &visp_core::session::Session, state: &AppState) -> SessionDto {
    SessionDto {
        session_id: session.id.clone(),
        status: format!("{:?}", session.status).to_lowercase(),
        project_path: session.project_path.display().to_string(),
        model_key: session.config.model_key.clone().unwrap_or_default(),
        model: session.config.model.clone(),
        last_user_message: session.last_user_message.clone().unwrap_or_default(),
        available_models: state.available_models.to_vec(),
        model_keys: state.model_config_keys.to_vec(),
        parent_id: session.parent_id.clone(),
    }
}

/// Build a default LlmConfig from the first available model config.
fn build_llm_config(state: &AppState, model_key: Option<&str>) -> visp_core::provider::LlmConfig {
    let configs = &state.model_configs;
    let model_config = if let Some(key) = model_key {
        configs.iter().find(|c| c.key() == key)
    } else {
        configs.first()
    };

    let mut config = visp_core::provider::LlmConfig {
        extra: state.default_llm_config_extra.as_ref().clone(),
        ..Default::default()
    };

    if let Some(mc) = model_config {
        config.model = mc.model.clone();
        config.model_key = Some(mc.key());
        config.provider = mc.provider.clone().or(Some(mc.protocol.clone()));
    }

    config
}
