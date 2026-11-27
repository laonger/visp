use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `visp_core::agent::PermissionKind` 的本地镜像（外部类型无法直接 impl serde）。
/// 序列化为 `"approval"` / `"question"` 字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    /// 工具审批弹窗
    Approval,
    /// 普通提问
    Question,
}

impl From<visp_core::agent::PermissionKind> for PermissionKind {
    fn from(k: visp_core::agent::PermissionKind) -> Self {
        match k {
            visp_core::agent::PermissionKind::Approval => PermissionKind::Approval,
            visp_core::agent::PermissionKind::Question => PermissionKind::Question,
        }
    }
}

/// 可序列化的 Agent 事件。
///
/// 由 EventHub 从 `AgentEventFrame` 转换而来，
/// 去除了不可序列化的 `mpsc::Sender`（UserQuery 的 respond 字段，
/// 由 EventHub 提取存入 pending_queries）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerializableAgentEvent {
    pub session_id: String,
    pub agent_name: String,
    pub parent_session_id: Option<String>,
    pub parent_session_name: Option<String>,
    pub event: SerializableEvent,
}

/// 可序列化的事件负载。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SerializableEvent {
    #[serde(rename = "text_delta")]
    TextDelta { delta: String },
    #[serde(rename = "thinking_block")]
    ThinkingBlock { content: Value },
    #[serde(rename = "thinking_delta")]
    ThinkingDelta { delta: String },
    #[serde(rename = "usage_info")]
    UsageInfo {
        input_tokens: u32,
        output_tokens: u32,
        tool_calls: u32,
        cache_creation_input_tokens: u32,
        cache_read_input_tokens: u32,
        /// 本次请求的累计成本（provider 提供时才有值）
        #[serde(default)]
        cost: Option<f64>,
        /// 缓存创建 5 分钟档明细（对象形态厂商才有值）
        #[serde(default)]
        cache_creation_5m_input_tokens: Option<u32>,
        /// 缓存创建 1 小时档明细（对象形态厂商才有值）
        #[serde(default)]
        cache_creation_1h_input_tokens: Option<u32>,
    },
    #[serde(rename = "usage_delta")]
    UsageDelta {
        input_tokens: u32,
        output_tokens: u32,
        cache_creation_input_tokens: u32,
        cache_read_input_tokens: u32,
    },
    #[serde(rename = "tool_call")]
    ToolCallRequest {
        call_id: String,
        tool_name: String,
        arguments: String,
    },
    #[serde(rename = "tool_result")]
    ToolCallResult {
        call_id: String,
        tool_name: String,
        content: String,
        is_error: bool,
        /// 结果分类（snake_case：success/failure/denied/cancelled/truncated）
        outcome: visp_core::agent::ToolOutcome,
    },
    #[serde(rename = "pre_tool_use")]
    PreToolUse {
        call_id: String,
        tool_name: String,
        requires_approval: bool,
    },
    #[serde(rename = "status_update")]
    StatusUpdate { message: String },
    #[serde(rename = "error")]
    Error { code: String, message: String },
    #[serde(rename = "user_query")]
    UserQuery {
        query_id: String,
        message: String,
        options: Vec<String>,
        allow_other: bool,
        /// 显式类型：approval（工具审批弹窗）/ question（普通提问）
        kind: PermissionKind,
    },
    #[serde(rename = "image_block")]
    ImageBlock {
        path: String,
        mime_type: String,
        #[serde(default)]
        remote_url: Option<String>,
    },
    #[serde(rename = "image_error")]
    ImageError { reason: String },
    #[serde(rename = "spawn_request")]
    SpawnRequest {
        call_id: String,
        subagent_type: String,
        description: String,
        prompt: String,
    },
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "game_preview_open")]
    GamePreviewOpen {
        #[serde(default)]
        path: Option<String>,
    },
    #[serde(rename = "capture_game_preview")]
    CaptureGamePreview { request_id: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_text_delta_serde_roundtrip() {
        let event = SerializableAgentEvent {
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
            event: SerializableEvent::TextDelta {
                delta: "Hello".into(),
            },
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"text_delta\""));
        assert!(json.contains("\"delta\":\"Hello\""));
        let parsed: SerializableAgentEvent = serde_json::from_str(&json).unwrap();
        match parsed.event {
            SerializableEvent::TextDelta { delta } => assert_eq!(delta, "Hello"),
            _ => panic!("expected TextDelta"),
        }
    }

    #[test]
    fn test_user_query_serde_roundtrip() {
        let event = SerializableAgentEvent {
            session_id: "s1".into(),
            agent_name: "explorer".into(),
            parent_session_id: None,
            parent_session_name: None,
            event: SerializableEvent::UserQuery {
                query_id: "q1".into(),
                message: "Choose a file".into(),
                options: vec!["a.rs".into(), "b.rs".into()],
                allow_other: true,
                kind: PermissionKind::Approval,
            },
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"user_query\""));
        assert!(json.contains("\"allow_other\":true"));
        let parsed: SerializableAgentEvent = serde_json::from_str(&json).unwrap();
        match parsed.event {
            SerializableEvent::UserQuery {
                query_id,
                options,
                allow_other,
                ..
            } => {
                assert_eq!(query_id, "q1");
                assert_eq!(options.len(), 2);
                assert!(allow_other);
            }
            _ => panic!("expected UserQuery"),
        }
    }

    #[test]
    fn test_done_serde() {
        let event = SerializableAgentEvent {
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
            event: SerializableEvent::Done,
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"done\""));
    }

    #[test]
    fn test_capture_game_preview_serde_roundtrip() {
        let event = SerializableAgentEvent {
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
            event: SerializableEvent::CaptureGamePreview {
                request_id: "req-1".into(),
            },
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"capture_game_preview\""));
        assert!(json.contains("\"request_id\":\"req-1\""));
        let parsed: SerializableAgentEvent = serde_json::from_str(&json).unwrap();
        match parsed.event {
            SerializableEvent::CaptureGamePreview { request_id } => {
                assert_eq!(request_id, "req-1")
            }
            _ => panic!("expected CaptureGamePreview"),
        }
    }
}
