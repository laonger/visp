use serde::Serialize;

/// HTTP 响应 DTO：会话信息
#[derive(Debug, Clone, Serialize)]
pub struct SessionDto {
    pub session_id: String,
    pub status: String,
    pub project_path: String,
    pub model_key: String,
    pub model: String,
    pub last_user_message: String,
    pub available_models: Vec<String>,
    pub model_keys: Vec<String>,
}

/// HTTP 响应 DTO：健康状态
#[derive(Debug, Serialize)]
pub struct HealthDto {
    pub alive: bool,
    pub version: String,
    pub uptime_seconds: u64,
}
