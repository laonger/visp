use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 浏览器测试页 (test/test.html) 运行后的测试结果
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TestResults {
    /// 通过的测试数
    pub passed: Option<usize>,
    /// 失败的测试数
    pub failed: Option<usize>,
    /// 失败的测试详情
    pub details: Option<Vec<String>>,
    /// 捕获的 JS 错误（window.onerror + console.error）
    #[serde(default)]
    pub errors: Vec<String>,
    /// 是否超时（测试未在 10s 内完成）。测试页的 runner 上报结果时通常不带此字段，
    /// 只有 TEST_BRIDGE 超时兜底才带上——缺省时默认 false（否则 serde 反序列化失败返回 422，
    /// 上报被拒导致 get_test_results 永远无结果，历史 bug：f30/f36）。
    #[serde(default)]
    pub timeout: bool,
    /// 页面文本内容（超时回退时使用）
    pub body_text: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_without_timeout_field() {
        // 测试页 runner 上报的典型 payload（无 timeout 字段）不能 422
        let json = r#"{"passed": 19, "failed": 0, "details": []}"#;
        let r: TestResults = serde_json::from_str(json).expect("缺少 timeout 字段也应反序列化成功");
        assert_eq!(r.passed, Some(19));
        assert_eq!(r.failed, Some(0));
        assert!(!r.timeout, "缺省 timeout 应为 false");
    }

    #[test]
    fn test_deserialize_with_timeout_field() {
        // TEST_BRIDGE 超时兜底 payload（含 timeout）
        let json = r#"{"timeout": true, "errors": ["boom"]}"#;
        let r: TestResults = serde_json::from_str(json).expect("兜底 payload 应反序列化成功");
        assert!(r.timeout);
        assert_eq!(r.errors, vec!["boom".to_string()]);
    }

    #[test]
    fn test_deserialize_full_payload() {
        // 完整 payload（runner 上报 + TEST_BRIDGE 追加 errors/url）
        let json = r#"{"passed": 5, "failed": 1, "details": ["test A failed"], "errors": [], "url": "http://x"}"#;
        let r: TestResults = serde_json::from_str(json).expect("完整 payload 应反序列化成功");
        assert_eq!(r.passed, Some(5));
        assert_eq!(r.failed, Some(1));
        assert!(!r.timeout);
    }
}

/// 按 session_id 索引的测试结果共享存储
pub type TestResultsStore = Arc<Mutex<HashMap<String, TestResults>>>;

/// 创建一个新的测试结果存储
pub fn new_store() -> TestResultsStore {
    Arc::new(Mutex::new(HashMap::new()))
}
