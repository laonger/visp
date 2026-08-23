use async_trait::async_trait;
use serde_json::json;
use std::time::{Duration, Instant};
use visp_core::test_results::{TestResults, TestResultsStore};
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// Get the results of the last test run from the browser test page (test/test.html).
///
/// The tool reads from a shared store that is populated by the daemon when
/// the injected JS in test/test.html POSTs results back after tests complete.
/// 内部轮询等待最多 `wait_timeout`：打开测试页后无需手动 sleep，调用即等结果。
pub struct GetTestResultsTool {
    pub results: TestResultsStore,
    /// 无结果时内部轮询等待的最长时间（默认 20s，测试可缩短）
    pub wait_timeout: Duration,
    /// 浏览器 JS 错误存储：超时无结果时附加页面错误，帮助定位测试页为何没上报
    pub js_errors: visp_core::JsErrorStore,
}

impl Default for GetTestResultsTool {
    fn default() -> Self {
        Self {
            results: visp_core::new_test_results_store(),
            wait_timeout: Duration::from_secs(20),
            js_errors: visp_core::new_js_error_store(),
        }
    }
}

/// 将 TestResults 格式化为工具输出文本。
fn format_results(r: &TestResults) -> String {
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
    output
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

        // 内部轮询等待：测试页在浏览器中运行并上报需要数秒（runner 2s 上报 + TEST_BRIDGE 10s 兜底）。
        // 工具在此等待至多 wait_timeout，主 agent 无需手动 sleep/反复重试/猜测时序。
        let deadline = Instant::now() + self.wait_timeout;
        loop {
            {
                let store = self.results.lock().unwrap();
                if let Some(r) = store.get(session_id) {
                    return ToolResult::success(format_results(r));
                }
            }
            if Instant::now() >= deadline {
                // 附加浏览器 JS 错误（若存在）：帮助定位测试页为何没上报
                let browser_errors = visp_core::js_errors::get_errors(&self.js_errors, session_id);
                if browser_errors.is_empty() {
                    return ToolResult::error(
                        "No test results available yet (waited up to 20s). Check the ORDER: you must FIRST build \
                         test/test.html (run_esbuild test:true), THEN open it in the preview drawer, THEN call this \
                         tool — calling it before opening the test page (or after opening an OLD build) waits in vain \
                         (f47: 12 calls all 'No test results' due to wrong order). Also do NOT switch the preview \
                         while waiting, and do NOT create alternative test pages.",
                    );
                }
                let mut output = String::from(
                    "No test results available yet (waited up to 20s), and the browser reported JS errors:\n",
                );
                for e in browser_errors {
                    output.push_str(&format!(
                        "- {}: {}\n",
                        e.error_type.as_deref().unwrap_or("Error"),
                        e.message
                    ));
                    if let Some(stack) = &e.stack {
                        output.push_str(&format!("  {}\n", stack));
                    }
                }
                output.push_str(
                    "Fix these JS errors, rebuild the test page, and retry get_test_results.",
                );
                return ToolResult::error(output);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use visp_core::test_results::{TestResults, new_store};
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

        let tool = GetTestResultsTool {
            results: store,
            wait_timeout: Duration::from_millis(200),
            js_errors: visp_core::new_js_error_store(),
        };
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
        let tool = GetTestResultsTool {
            results: store,
            wait_timeout: Duration::from_millis(200),
            js_errors: visp_core::new_js_error_store(),
        };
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

        let tool = GetTestResultsTool {
            results: store,
            wait_timeout: Duration::from_millis(200),
            js_errors: visp_core::new_js_error_store(),
        };
        let ctx = make_context("sess-1");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(!result.is_error);
        assert!(result.content.contains("timed out"));
        assert!(result.content.contains("test output"));
    }

    #[tokio::test]
    async fn test_get_results_polls_until_data_arrives() {
        // 模拟测试页稍后才上报：异步 task 在 300ms 后插入结果，
        // execute 应通过内部轮询等到并返回，而不是立即报 "No test results"。
        let store = new_store();
        let store2 = store.clone();
        let sess = "sess-poll".to_string();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            store2.lock().unwrap().insert(
                sess,
                TestResults {
                    passed: Some(18),
                    failed: Some(0),
                    ..Default::default()
                },
            );
        });

        let tool = GetTestResultsTool {
            results: store,
            wait_timeout: Duration::from_secs(5),
            js_errors: visp_core::new_js_error_store(),
        };
        let ctx = make_context("sess-poll");
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(
            !result.is_error,
            "应等到轮询结果，实际错误: {}",
            result.content
        );
        assert!(result.content.contains("Passed: 18"));
        assert!(result.content.contains("Failed: 0"));
    }
}
