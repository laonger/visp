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
    pub errors: Vec<String>,
    /// 是否超时（测试未在 10s 内完成）
    pub timeout: bool,
    /// 页面文本内容（超时回退时使用）
    pub body_text: Option<String>,
}

/// 按 session_id 索引的测试结果共享存储
pub type TestResultsStore = Arc<Mutex<HashMap<String, TestResults>>>;

/// 创建一个新的测试结果存储
pub fn new_store() -> TestResultsStore {
    Arc::new(Mutex::new(HashMap::new()))
}
