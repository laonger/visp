use std::path::PathBuf;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;

use crate::http::dto::SessionDto;
use crate::http::AppState;

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<SessionDto>>, (StatusCode, String)> {
    let sessions = state.session_mgr.list().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let dtos = sessions.iter().map(session_to_dto).collect();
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

    Ok((StatusCode::CREATED, Json(session_to_dto(&session))))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionDto>, (StatusCode, String)> {
    let session = state
        .session_mgr
        .get(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(session_to_dto(&session)))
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

fn session_to_dto(session: &visp_core::session::Session) -> SessionDto {
    SessionDto {
        session_id: session.id.clone(),
        status: format!("{:?}", session.status).to_lowercase(),
        project_path: session.project_path.display().to_string(),
        model_key: session.config.model_key.clone().unwrap_or_default(),
        model: session.config.model.clone(),
        last_user_message: session.last_user_message.clone().unwrap_or_default(),
        available_models: Vec::new(),
        model_keys: Vec::new(),
    }
}

/// Build a default LlmConfig from the first available model config.
fn build_llm_config(
    state: &AppState,
    model_key: Option<&str>,
) -> visp_core::provider::LlmConfig {
    let configs = &state.model_configs;
    let model_config = if let Some(key) = model_key {
        configs.iter().find(|c| c.key() == key)
    } else {
        configs.first()
    };

    let mut config = visp_core::provider::LlmConfig::default();
    config.extra = state.default_llm_config_extra.as_ref().clone();

    if let Some(mc) = model_config {
        config.model = mc.model.clone();
        config.model_key = Some(mc.key());
        config.provider = mc.provider.clone().or(Some(mc.protocol.clone()));
    }

    config
}
