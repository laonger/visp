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
         Optional 'path' selects the file to load (relative to project root, \
         default 'index.html'); pass 'test/test.html' to open the browser \
         test page and collect results via get_test_results."
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File to load in the preview (relative to project root). Defaults to 'index.html'. Use 'test/test.html' to open the browser test page."
                }
            }
        })
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let global_tx = match &context.global_tx {
            Some(tx) => tx.clone(),
            None => {
                return ToolResult::error(
                    "[Game Preview] open_game_preview requires multi-agent mode \
                     (global_tx not available)",
                );
            }
        };

        let path = arguments
            .get("path")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // 记录预览抽屉状态：get_test_results / get_browser_errors 据此判断页面是否已打开。
        // 页面路径与前端实际加载路径一致（无 path 参数时默认 index.html）。
        if let Some(sid) = &context.session_id {
            let opened_path = path.clone().unwrap_or_else(|| "index.html".to_string());
            visp_core::session_state::global().mark_preview_open(sid, &opened_path);
        }

        let envelope = Envelope {
            session_id: context.session_id.clone().unwrap_or_default(),
            message: AgentMessage::OpenGamePreview { path },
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
        assert!(matches!(
            envelope.message,
            AgentMessage::OpenGamePreview { path: None }
        ));
        assert_eq!(envelope.session_id, "sess-1");
    }

    #[tokio::test]
    async fn test_open_game_preview_with_path() {
        let (tx, mut rx) = mpsc::channel(8);
        let tool = OpenGamePreviewTool;
        let ctx = tool_ctx(tx);

        let result = tool
            .execute(json!({ "path": "test/test.html" }), &ctx)
            .await;
        assert!(
            !result.is_error,
            "expected success, got: {}",
            result.content
        );

        let envelope = rx.try_recv().expect("expected OpenGamePreview envelope");
        match envelope.message {
            AgentMessage::OpenGamePreview { path } => {
                assert_eq!(path.as_deref(), Some("test/test.html"));
            }
            _ => panic!("expected OpenGamePreview message"),
        }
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

    #[tokio::test]
    async fn test_open_game_preview_records_preview_state() {
        let (tx, _rx) = mpsc::channel(8);
        let tool = OpenGamePreviewTool;
        let sid = "sess-preview-record";
        let ctx = ToolContext {
            working_dir: std::path::PathBuf::from("/tmp"),
            session_id: Some(sid.to_string()),
            permission_rules: None,
            global_tx: Some(tx),
            visp_trace_id: None,
            iter_span_w3c_id: None,
        };

        // 带 path：记录 test/test.html
        let result = tool
            .execute(json!({ "path": "test/test.html" }), &ctx)
            .await;
        assert!(
            !result.is_error,
            "expected success, got: {}",
            result.content
        );
        let p = visp_core::session_state::global()
            .preview(sid)
            .expect("预览状态应已记录");
        assert_eq!(p.path, "test/test.html");

        // 无 path：默认 index.html（覆盖式记录）
        let result = tool.execute(json!({}), &ctx).await;
        assert!(
            !result.is_error,
            "expected success, got: {}",
            result.content
        );
        let p = visp_core::session_state::global()
            .preview(sid)
            .expect("预览状态应已覆盖");
        assert_eq!(p.path, "index.html");
    }
}
