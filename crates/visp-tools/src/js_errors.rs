use async_trait::async_trait;
use serde_json::json;
use visp_core::js_errors::JsErrorStore;
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// Get recent browser JS errors collected from preview pages (game/test).
///
/// Reads directly from the shared store (same-process shared memory), same as
/// get_test_results. Returns aggregated errors grouped by page with stack info.
pub struct GetBrowserErrorsTool {
    pub errors: JsErrorStore,
}

#[async_trait]
impl Tool for GetBrowserErrorsTool {
    fn name(&self) -> &str {
        "get_browser_errors"
    }

    fn description(&self) -> &str {
        "Get recent JavaScript errors captured from the preview pages (game page or test page) \
         via the injected error bridge. Use this when the game shows a black/blank screen or \
         when get_test_results returns no results — the real JS error (with stack) tells you \
         what to fix. Errors are reported independently of test results, so page crashes are \
         captured too. Returns errors grouped by page with occurrence counts."
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {}
        })
    }

    async fn execute(&self, _arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let session_id = match &context.session_id {
            Some(id) => id,
            None => return ToolResult::error("No session ID available"),
        };

        let errors = visp_core::js_errors::get_errors(&self.errors, session_id);
        if errors.is_empty() {
            return ToolResult::error(
                "No browser JS errors recorded (page may not have loaded, or no JS error occurred).",
            );
        }

        let mut output = String::new();
        output.push_str(&format!("Browser JS errors ({}):\n", errors.len()));
        for e in errors {
            output.push_str("\n---\n");
            if !e.page_url.is_empty() {
                output.push_str(&format!("page: {}\n", e.page_url));
            }
            let type_str = e.error_type.as_deref().unwrap_or("Error");
            output.push_str(&format!("{}: {}\n", type_str, e.message));
            if e.count > 1 {
                output.push_str(&format!("(occurred {} times)\n", e.count));
            }
            if let Some(stack) = &e.stack {
                output.push_str(&format!("stack: {}\n", stack));
            }
        }
        ToolResult::success(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use visp_core::js_errors::{JsError, new_store};

    fn make_context(session_id: &str) -> ToolContext {
        ToolContext {
            working_dir: std::path::PathBuf::from("/tmp"),
            session_id: Some(session_id.to_string()),
            permission_rules: None,
            global_tx: None,
            visp_trace_id: None,
            iter_span_w3c_id: None,
        }
    }

    fn seed_error(store: &JsErrorStore, session: &str) {
        let mut map = store.lock().unwrap();
        map.insert(
            session.to_string(),
            std::collections::VecDeque::from([JsError {
                page_url: "/api/sessions/x/preview/test/test.html".into(),
                error_type: Some("TypeError".into()),
                message: "boom".into(),
                stack: Some("  at run (test.html:124)".into()),
                source: Some("http://127.0.0.1:8080/test.html".into()),
                line: Some(124),
                col: Some(10),
                count: 3,
                timestamp_ms: 1000,
            }]),
        );
    }

    #[tokio::test]
    async fn test_get_browser_errors_formats() {
        let store = new_store();
        seed_error(&store, "s1");
        let tool = GetBrowserErrorsTool { errors: store };
        let ctx = make_context("s1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(!result.is_error);
        assert!(result.content.contains("boom"));
        assert!(result.content.contains("TypeError"));
        assert!(result.content.contains("occurred 3 times"));
        assert!(result.content.contains("at run (test.html:124)"));
        assert!(result.content.contains("/preview/test/test.html"));
    }

    #[tokio::test]
    async fn test_get_browser_errors_empty() {
        let store = new_store();
        let tool = GetBrowserErrorsTool { errors: store };
        let ctx = make_context("s1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(result.is_error);
        assert!(result.content.contains("No browser JS errors"));
    }
}
