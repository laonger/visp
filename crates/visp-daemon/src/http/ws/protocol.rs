use serde::Deserialize;

use crate::http::event::SerializableAgentEvent;

/// 客户端 -> 服务端消息（WebSocket）
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum WsClientMessage {
    #[serde(rename = "user_input")]
    UserInput {
        text: String,
        session_id: String,
        #[allow(dead_code)]
        request_id: String,
    },
    #[serde(rename = "config_update")]
    ConfigUpdate {
        session_id: String,
        config: ConfigUpdateBody,
    },
    #[serde(rename = "user_response")]
    UserResponse {
        query_id: String,
        selected_index: i32,
        text: Option<String>,
    },
    #[serde(rename = "capture_response")]
    CaptureResponse {
        request_id: String,
        path: String,
        error: Option<String>,
    },
    #[serde(rename = "cancel")]
    Cancel { session_id: String },
    #[serde(rename = "join_session")]
    JoinSession { session_id: String },
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfigUpdateBody {
    pub model_key: Option<String>,
    pub temperature: Option<f64>,
}

/// 服务端 -> 客户端消息（WebSocket）
/// 直接序列化 SerializableAgentEvent 为 JSON
#[allow(dead_code)]
pub type WsServerMessage = SerializableAgentEvent;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_input_deserialize() {
        let json = r#"{"type":"user_input","text":"hello","session_id":"s1","request_id":"1"}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        match msg {
            WsClientMessage::UserInput {
                text,
                session_id,
                request_id,
            } => {
                assert_eq!(text, "hello");
                assert_eq!(session_id, "s1");
                assert_eq!(request_id, "1");
            }
            _ => panic!("expected UserInput"),
        }
    }

    #[test]
    fn test_cancel_deserialize() {
        let json = r#"{"type":"cancel","session_id":"s1"}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        assert!(matches!(msg, WsClientMessage::Cancel { .. }));
    }

    #[test]
    fn test_join_session_deserialize() {
        let json = r#"{"type":"join_session","session_id":"s1"}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        match msg {
            WsClientMessage::JoinSession { session_id } => assert_eq!(session_id, "s1"),
            _ => panic!("expected JoinSession"),
        }
    }

    #[test]
    fn test_user_response_deserialize() {
        let json = r#"{"type":"user_response","query_id":"q1","selected_index":0,"text":null}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        match msg {
            WsClientMessage::UserResponse {
                query_id,
                selected_index,
                text,
            } => {
                assert_eq!(query_id, "q1");
                assert_eq!(selected_index, 0);
                assert!(text.is_none());
            }
            _ => panic!("expected UserResponse"),
        }
    }

    #[test]
    fn test_capture_response_deserialize() {
        let json = r#"{"type":"capture_response","request_id":"req-1","path":"/sess/.visp/images/shot.png"}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        match msg {
            WsClientMessage::CaptureResponse {
                request_id,
                path,
                error,
            } => {
                assert_eq!(request_id, "req-1");
                assert_eq!(path, "/sess/.visp/images/shot.png");
                assert!(error.is_none());
            }
            _ => panic!("expected CaptureResponse"),
        }
    }

    #[test]
    fn test_capture_response_deserialize_with_error() {
        let json = r#"{"type":"capture_response","request_id":"req-2","path":"","error":"截图失败: timeout"}"#;
        let msg: WsClientMessage = serde_json::from_str(json).unwrap();
        match msg {
            WsClientMessage::CaptureResponse {
                request_id,
                path,
                error,
            } => {
                assert_eq!(request_id, "req-2");
                assert_eq!(path, "");
                assert_eq!(error.as_deref(), Some("截图失败: timeout"));
            }
            _ => panic!("expected CaptureResponse"),
        }
    }
}
