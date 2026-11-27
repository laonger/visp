use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;

use visp_core::agent::{AgentMessage, Envelope};
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// Capture a screenshot of the game shown in the preview drawer.
///
/// The tool sends a `CaptureGamePreview` request through the global event bus
/// (with a oneshot channel). The orchestrator forwards it to the EventHub,
/// which broadcasts it over WebSocket to the frontend; the frontend captures
/// the iframe, uploads the image, and replies with the saved file path via WS.
/// This tool blocks until the path comes back (10s timeout).
pub struct CaptureGamePreviewTool;

#[async_trait]
impl Tool for CaptureGamePreviewTool {
    fn name(&self) -> &str {
        "capture_game_preview"
    }

    fn description(&self) -> &str {
        "Capture a screenshot of the game currently shown in the preview drawer. \
         Saves the screenshot to the session's images directory and returns the \
         file path, which can be displayed to the user with <image: path>. \
         Call this only after the game preview is open. \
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
                    "[Capture] capture_game_preview requires multi-agent mode \
                     (global_tx not available)",
                );
            }
        };

        let request_id = uuid::Uuid::new_v4().to_string();
        let (respond_tx, mut respond_rx) = mpsc::channel::<Result<String, String>>(1);

        let envelope = Envelope {
            session_id: context.session_id.clone().unwrap_or_default(),
            message: AgentMessage::CaptureGamePreview {
                request_id,
                respond: respond_tx,
            },
            trace_context: None,
        };

        if let Err(e) = global_tx.send(envelope).await {
            return ToolResult::error(format!("[Capture] Failed to send capture request: {e}"));
        }

        match tokio::time::timeout(Duration::from_secs(10), respond_rx.recv()).await {
            Ok(Some(Ok(path))) if !path.is_empty() => {
                ToolResult::success(format!("截图已保存: {path}\n<image: {path}>"))
            }
            Ok(Some(Ok(_))) => {
                ToolResult::error("[Capture] 截图失败: 前端未返回有效截图路径")
            }
            Ok(Some(Err(e))) => ToolResult::error(format!("[Capture] 截图失败: {e}")),
            Ok(None) => ToolResult::error("[Capture] 截图回传通道意外关闭"),
            Err(_) => ToolResult::error("[Capture] 截图超时（10s），请重试"),
        }
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
