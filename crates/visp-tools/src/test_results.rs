use async_trait::async_trait;
use serde_json::json;
use visp_core::test_results::TestResultsStore;
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// Get the results of the last test run from the browser test page (test/test.html).
///
/// The tool reads from a shared store that is populated by the daemon when
/// the injected JS in test/test.html POSTs results back after tests complete.
pub struct GetTestResultsTool {
    pub results: TestResultsStore,
}

#[async_trait]
impl Tool for GetTestResultsTool {
    fn name(&self) -> &str {
        "get_test_results"
    }

    fn description(&self) -> &str {
        "Get the results of the last test run from the browser test page (test/test.html). \
         Returns passed/failed counts, error details, and any JS errors captured. \
         Call this after test/test.html has been opened in the preview drawer and tests have run. \
         This does not require any arguments."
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

        let store = self.results.lock().unwrap();
        match store.get(session_id) {
            Some(r) => {
                let mut output = String::new();
                if r.timeout {
                    output.push_str("WARNING: Test timed out (did not complete within 10s)\n\n");
                }
                if let Some(passed) = r.passed {
                    output.push_str(&format!("Passed: {}\n", passed));
                }
                if let Some(failed) = r.failed {
                    output.push_str(&format!("Failed: {}\n", failed));
                }
                if !r.errors.is_empty() {
                    output.push_str(&format!("\nJS Errors ({}):\n", r.errors.len()));
                    for err in &r.errors {
                        output.push_str(&format!("  - {}\n", err));
                    }
                }
                if let Some(details) = &r.details
                    && !details.is_empty()
                {
                    output.push_str("\nFailed test details:\n");
                    for d in details {
                        output.push_str(&format!("  - {}\n", d));
                    }
                }
                if let Some(body) = &r.body_text {
                    output.push_str(&format!("\nPage text:\n{}\n", body));
                }
                if output.is_empty() {
                    output.push_str("No test results recorded yet.");
                }
                ToolResult::success(output)
            }
            None => ToolResult::error(
                "No test results available yet. The test page (test/test.html) must be opened in \
                 the preview drawer and the injected JS auto-reports results ~10s after the page \
                 loads. If you just opened the page, WAIT at least 10 seconds (e.g. sleep 12) \
                 before calling this tool again. If results still don't appear after waiting, \
                 the test page may have a JS error — capture a screenshot to inspect.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use visp_core::test_results::{new_store, TestResults};
    use visp_core::tool::{Tool, ToolContext, ToolResult};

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

    #[tokio::test]
    async fn test_get_results_returns_data() {
        let store = new_store();
        store.lock().unwrap().insert(
            "sess-1".to_string(),
            TestResults {
                passed: Some(5),
                failed: Some(2),
                errors: vec!["TypeError: x is undefined".to_string()],
                ..Default::default()
            },
        );

        let tool = GetTestResultsTool { results: store };
        let ctx = make_context("sess-1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(!result.is_error);
        assert!(result.content.contains("Passed: 5"));
        assert!(result.content.contains("Failed: 2"));
        assert!(result.content.contains("TypeError: x is undefined"));
    }

    #[tokio::test]
    async fn test_get_results_no_data() {
        let store = new_store();
        let tool = GetTestResultsTool { results: store };
        let ctx = make_context("sess-1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(result.is_error);
        assert!(result.content.contains("No test results available"));
    }

    #[tokio::test]
    async fn test_get_results_timeout() {
        let store = new_store();
        store.lock().unwrap().insert(
            "sess-1".to_string(),
            TestResults {
                timeout: true,
                body_text: Some("test output".to_string()),
                ..Default::default()
            },
        );

        let tool = GetTestResultsTool { results: store };
        let ctx = make_context("sess-1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(!result.is_error);
        assert!(result.content.contains("timed out"));
        assert!(result.content.contains("test output"));
    }
}
