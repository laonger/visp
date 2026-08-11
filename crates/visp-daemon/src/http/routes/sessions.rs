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

/// GET /sessions/:id/images/:filename - serve image files from the session's
/// project `.visp/images/` directory. Used by the web frontend to display
/// LLM-generated images (base64-decoded and saved by the provider).
pub async fn image(
    State(state): State<AppState>,
    Path((id, filename)): Path<(String, String)>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    use axum::response::IntoResponse;

    let session = state
        .session_mgr
        .get(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    let image_path = session
        .project_path
        .join(".visp")
        .join("images")
        .join(&filename);

    if !image_path.exists() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("image not found: {filename}"),
        ));
    }

    // Prevent path traversal
    let canonical = image_path
        .canonicalize()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let images_dir = session
        .project_path
        .join(".visp")
        .join("images")
        .canonicalize()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if !canonical.starts_with(&images_dir) {
        return Err((StatusCode::FORBIDDEN, "path traversal denied".into()));
    }

    let bytes = std::fs::read(&canonical)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Determine content type from extension
    let content_type = match canonical.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    };

    Ok(([(axum::http::header::CONTENT_TYPE, content_type)], bytes).into_response())
}

/// POST /sessions/:id/images - upload an image file to the session's
/// project `.visp/images/` directory. Used by the web frontend's "+"
/// button to attach images to user messages.
pub async fn upload_image(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: axum::extract::Multipart,
) -> Result<Json<UploadImageResponse>, (StatusCode, String)> {
    let session = state
        .session_mgr
        .get(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    // Read the first field from multipart (the file)
    let field = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart error: {e}")))?
        .ok_or((StatusCode::BAD_REQUEST, "no file field".into()))?;

    let filename = field
        .file_name()
        .ok_or((StatusCode::BAD_REQUEST, "missing filename".into()))?
        .to_string();

    let content_type = field
        .content_type()
        .unwrap_or("application/octet-stream")
        .to_string();

    let data = field
        .bytes()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("read body: {e}")))?;

    // 20MB limit
    if data.len() > 20 * 1024 * 1024 {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "image too large (max 20MB)".into(),
        ));
    }

    // Determine extension from content type or original filename
    let ext = content_type
        .split('/')
        .nth(1)
        .filter(|e| !e.is_empty())
        .map(|e| e.to_string())
        .unwrap_or_else(|| {
            std::path::Path::new(&filename)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("png")
                .to_string()
        });

    let images_dir = session.project_path.join(".visp").join("images");
    std::fs::create_dir_all(&images_dir).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("create dir: {e}"),
        )
    })?;

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    static IMAGE_INDEX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let index = IMAGE_INDEX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let saved_filename = format!("{timestamp}_{index}_upload.{ext}");
    let saved_path = images_dir.join(&saved_filename);

    std::fs::write(&saved_path, &data).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("write file: {e}"),
        )
    })?;

    let abs_path = saved_path.to_string_lossy().into_owned();

    tracing::info!(
        session_id = %id,
        filename = %saved_filename,
        size = data.len(),
        "image uploaded"
    );

    Ok(Json(UploadImageResponse { path: abs_path }))
}

#[derive(serde::Serialize)]
pub struct UploadImageResponse {
    pub path: String,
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
