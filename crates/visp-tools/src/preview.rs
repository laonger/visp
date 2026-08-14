use async_trait::async_trait;
use serde_json::json;

use visp_core::agent::{AgentMessage, Envelope};
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// Open the game preview drawer in the frontend.
///
/// The LLM calls this tool after finishing generating a playable game to
/// signal the desktop frontend to open the preview panel. The signal is
/// forwarded through the global event bus (AgentMessage::OpenGamePreview)
/// to the EventHub, which broadcasts it over WebSocket to the frontend.
pub struct OpenGamePreviewTool;

#[async_trait]
impl Tool for OpenGamePreviewTool {
    fn name(&self) -> &str {
        "open_game_preview"
    }

    fn description(&self) -> &str {
        "Open the generated game's preview panel in the desktop UI. \
         Call this ONLY after the game has been fully generated and saved \
         (all files written, no pending steps). The frontend will display \
         the game in a preview drawer so the user can play it immediately. \
         This does not require any arguments."
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {}
        })
    }

    async fn execute(&self, _arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let global_tx = match &context.global_tx {
            Some(tx) => tx.clone(),
            None => {
                return ToolResult::error(
                    "[Game Preview] open_game_preview requires multi-agent mode \
                     (global_tx not available)",
                );
            }
        };

        let envelope = Envelope {
            session_id: context.session_id.clone().unwrap_or_default(),
            message: AgentMessage::OpenGamePreview,
            trace_context: None,
        };

        if let Err(e) = global_tx.send(envelope).await {
            return ToolResult::error(format!(
                "[Game Preview] Failed to send open preview signal: {e}"
            ));
        }

        ToolResult::success("Game preview opened")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn tool_ctx(global_tx: mpsc::Sender<Envelope>) -> ToolContext {
        ToolContext {
            working_dir: std::path::PathBuf::from("/tmp"),
            session_id: Some("sess-1".to_string()),
            permission_rules: None,
            global_tx: Some(global_tx),
            visp_trace_id: None,
            iter_span_w3c_id: None,
        }
    }

    #[tokio::test]
    async fn test_open_game_preview_sends_message() {
        let (tx, mut rx) = mpsc::channel(8);
        let tool = OpenGamePreviewTool;
        let ctx = tool_ctx(tx);

        let result = tool.execute(json!({}), &ctx).await;
        assert!(
            !result.is_error,
            "expected success, got: {}",
            result.content
        );

        let envelope = rx.try_recv().expect("expected OpenGamePreview envelope");
        assert!(matches!(envelope.message, AgentMessage::OpenGamePreview));
        assert_eq!(envelope.session_id, "sess-1");
    }

    #[tokio::test]
    async fn test_open_game_preview_without_global_tx() {
        let tool = OpenGamePreviewTool;
        let ctx = ToolContext {
            working_dir: std::path::PathBuf::from("/tmp"),
            session_id: Some("sess-1".to_string()),
            permission_rules: None,
            global_tx: None,
            visp_trace_id: None,
            iter_span_w3c_id: None,
        };

        let result = tool.execute(json!({}), &ctx).await;
        assert!(result.is_error);
        assert!(result.content.contains("global_tx"));
    }
}
