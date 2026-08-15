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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// HTTP 响应 DTO：会话消息
#[derive(Debug, Clone, Serialize)]
pub struct MessageDto {
    pub role: String,
    pub kind: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_result_is_error: Option<bool>,
    /// 用户附带的图片数据（JSON 数组字符串，空则省略）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images_json: Option<String>,
}

/// HTTP 响应 DTO：子会话（含消息，用于恢复 agent block 历史）
#[derive(Debug, Clone, Serialize)]
pub struct ChildSessionDto {
    pub session_id: String,
    pub agent_name: String,
    pub messages: Vec<MessageDto>,
}

/// HTTP 响应 DTO：健康状态
#[derive(Debug, Serialize)]
pub struct HealthDto {
    pub alive: bool,
    pub version: String,
    pub uptime_seconds: u64,
}
