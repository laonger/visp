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
/// 解析图片文件路径：先查 `{project}/.visp/images/{filename}`，不存在则回退
/// `{project}/{filename}`（项目根，兼容主 agent 复制截图到项目根的场景）。
/// 返回可安全服务的文件路径；两处都不存在或存在路径穿越风险时返回 None。
fn resolve_image_path(
    project_path: &std::path::Path,
    filename: &str,
) -> Option<std::path::PathBuf> {
    let project_canon = project_path.canonicalize().ok()?;

    let safe_within = |candidate: std::path::PathBuf| -> Option<std::path::PathBuf> {
        if !candidate.exists() {
            return None;
        }
        let canonical = candidate.canonicalize().ok()?;
        if !canonical.starts_with(&project_canon) {
            return None; // path traversal denied
        }
        Some(canonical)
    };

    let in_images = project_path.join(".visp").join("images").join(filename);
    safe_within(in_images).or_else(|| safe_within(project_path.join(filename)))
}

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

    let Some(canonical) = resolve_image_path(&session.project_path, &filename) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("image not found: {filename}"),
        ));
    };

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
        images_json: if msg.images.is_empty() {
            None
        } else {
            serde_json::to_string(&msg.images).ok()
        },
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

    build_llm_config_from_model(model_config, &state.default_llm_config_extra)
}

/// Core logic of `build_llm_config`, pure for testability.
///
/// 应用模型配置（model/provider/temperature/max_tokens/max_context_tokens/
/// use_tool/image_generation）。此前只设置了 model/model_key/provider，
/// 导致 max_tokens 停留在默认值 4096：thinking 模型（如 Ali/DeepSeek）
/// 思考到 4096 token 即被截断，永远无法输出实际内容。
fn build_llm_config_from_model(
    model_config: Option<&visp_config::LlmModelConfig>,
    default_extra: &std::collections::HashMap<String, String>,
) -> visp_core::provider::LlmConfig {
    let mut config = visp_core::provider::LlmConfig {
        extra: default_extra.clone(),
        ..Default::default()
    };

    if let Some(mc) = model_config {
        visp_config::apply_model_override(&mut config, mc);
        config.model_key = Some(mc.key());
    }

    config
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model_config() -> visp_config::LlmModelConfig {
        visp_config::LlmModelConfig {
            name: "Test Model".into(),
            protocol: "openai".into(),
            wire: None,
            provider: Some("TestProvider".into()),
            model: "test-model".into(),
            api_key: Some("sk-test".into()),
            base_url: None,
            temperature: Some(0.3),
            max_output_tokens: Some(128_000),
            max_context_tokens: Some(256_000),
            thinking_budget_tokens: Some(12_800),
            use_tool: Some(true),
            image_generation: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn test_build_llm_config_applies_max_tokens() {
        let cfg = build_llm_config_from_model(Some(&model_config()), &Default::default());
        // Regression: max_tokens used to stay at LlmConfig::default() = 4096,
        // truncating thinking models mid-reasoning (finish_reason=length).
        assert_eq!(cfg.max_output_tokens, 128_000);
        assert_eq!(cfg.max_context_tokens, 256_000);
        assert_eq!(cfg.temperature, 0.3);
        assert_eq!(cfg.model, "test-model");
        assert_eq!(cfg.model_key.as_deref(), Some("TestProvider/Test Model"));
    }

    #[test]
    fn test_build_llm_config_without_model_keeps_defaults() {
        let cfg = build_llm_config_from_model(None, &Default::default());
        assert_eq!(
            cfg.max_output_tokens,
            visp_core::provider::LlmConfig::default().max_output_tokens
        );
        assert!(cfg.model_key.is_none());
    }

    #[test]
    fn test_message_to_dto_with_images() {
        use visp_core::message::ImageData;

        let mut msg = visp_core::message::Message::user("看图");
        msg.images = vec![ImageData {
            path: "/tmp/a.png".into(),
            base64: "aGVsbG8=".into(),
            mime_type: "image/png".into(),
        }];

        let dto = message_to_dto(&msg);

        let json = dto.images_json.expect("images_json 应为 Some");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let arr = parsed.as_array().expect("应为 JSON 数组");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["path"], "/tmp/a.png");
        assert_eq!(arr[0]["base64"], "aGVsbG8=");
        assert_eq!(arr[0]["mime_type"], "image/png");
    }

    #[test]
    fn test_message_to_dto_without_images_skips_field() {
        let msg = visp_core::message::Message::user("没有图");

        let dto = message_to_dto(&msg);

        assert!(dto.images_json.is_none());
        // serde skip_serializing_if：序列化后 JSON 不含 images_json 字段
        let json = serde_json::to_string(&dto).unwrap();
        assert!(!json.contains("images_json"));
    }

    #[test]
    fn test_resolve_image_path_in_images_dir() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        let images_dir = project.join(".visp").join("images");
        std::fs::create_dir_all(&images_dir).unwrap();
        std::fs::write(images_dir.join("shot.png"), b"png").unwrap();

        let resolved = resolve_image_path(project, "shot.png");
        let p = resolved.expect("should resolve from .visp/images");
        assert_eq!(p.file_name().unwrap(), "shot.png");
        assert!(p.starts_with(&images_dir.canonicalize().unwrap()));
    }

    #[test]
    fn test_resolve_image_path_falls_back_to_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        // 项目根有 screenshot.png（主 agent 复制场景），.visp/images 为空
        std::fs::write(project.join("screenshot.png"), b"png").unwrap();

        let resolved = resolve_image_path(project, "screenshot.png");
        let p = resolved.expect("should fall back to project root");
        assert_eq!(p.file_name().unwrap(), "screenshot.png");
        assert_eq!(p, project.join("screenshot.png").canonicalize().unwrap());
    }

    #[test]
    fn test_resolve_image_path_missing_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        std::fs::create_dir_all(project.join(".visp").join("images")).unwrap();

        assert!(resolve_image_path(project, "nope.png").is_none());
    }

    #[test]
    fn test_resolve_image_path_traversal_denied() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        std::fs::create_dir_all(project.join(".visp").join("images")).unwrap();
        // 在项目外创建文件，尝试用 ../ 穿越
        let outside = dir.path().parent().unwrap().join("outside_secret.png");
        std::fs::write(&outside, b"secret").unwrap();

        assert!(resolve_image_path(project, "../outside_secret.png").is_none());
    }
}
