use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// 浏览器 JS 错误采集桥：页面错误独立上报到 daemon，主 agent 可查询。
///
/// 桥上报的单条原始错误（无 count，count 由 store 聚合生成）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsErrorInput {
    /// 错误类型（如 TypeError；console.error 传字符串时可为空）
    #[serde(default)]
    pub error_type: Option<String>,
    /// 错误消息
    #[serde(default)]
    pub message: String,
    /// 错误堆栈（压缩代码定位关键，截断 ~2000 字符）
    #[serde(default)]
    pub stack: Option<String>,
    /// 错误发生文件完整 URL
    #[serde(default)]
    pub source: Option<String>,
    /// 行号
    #[serde(default)]
    pub line: Option<u64>,
    /// 列号
    #[serde(default)]
    pub col: Option<u64>,
}

/// 存储中的聚合错误（count = 同 (message, source, line) 出现次数）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsError {
    /// 发生错误的页面（相对路径，如 /api/sessions/xxx/preview/test/test.html）
    pub page_url: String,
    #[serde(default)]
    pub error_type: Option<String>,
    pub message: String,
    #[serde(default)]
    pub stack: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub col: Option<u64>,
    /// 同错误出现次数（聚合）
    pub count: u32,
    /// 首次出现时间（毫秒时间戳）
    pub timestamp_ms: i64,
}

/// 每个 session 最多保留的错误组数（环形截断，保留最近）
const MAX_ERROR_GROUPS: usize = 50;

/// 按 session_id 索引的错误共享存储
pub type JsErrorStore = Arc<Mutex<HashMap<String, VecDeque<JsError>>>>;

/// 创建新的错误存储
pub fn new_store() -> JsErrorStore {
    Arc::new(Mutex::new(HashMap::new()))
}

/// 将桥上报的原始错误按 (message, source, line) 聚合写入 store。
/// 同错误 count+1 并保留首次时间；不同错误各自成组；超出 MAX_ERROR_GROUPS 截断最旧。
pub fn record_errors(
    store: &JsErrorStore,
    session_id: &str,
    page_url: &str,
    errors: Vec<JsErrorInput>,
    now_ms: i64,
) {
    if errors.is_empty() {
        return;
    }
    let mut map = store.lock().unwrap();
    let deque = map.entry(session_id.to_string()).or_default();

    for e in errors {
        // 查找现有组（按 message+source+line 聚合键）
        if let Some(existing) = deque
            .iter_mut()
            .find(|g| g.message == e.message && g.source == e.source && g.line == e.line)
        {
            existing.count = existing.count.saturating_add(1);
            continue;
        }
        deque.push_back(JsError {
            page_url: page_url.to_string(),
            error_type: e.error_type,
            message: e.message,
            stack: e.stack,
            source: e.source,
            line: e.line,
            col: e.col,
            count: 1,
            timestamp_ms: now_ms,
        });
    }

    // 环形截断：保留最近 MAX_ERROR_GROUPS 组
    while deque.len() > MAX_ERROR_GROUPS {
        deque.pop_front();
    }
}

/// 获取某 session 的聚合错误（按时间倒序，最新在前）。
pub fn get_errors(store: &JsErrorStore, session_id: &str) -> Vec<JsError> {
    let map = store.lock().unwrap();
    match map.get(session_id) {
        Some(deque) => deque.iter().rev().cloned().collect(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(message: &str, source: &str, line: Option<u64>) -> JsErrorInput {
        JsErrorInput {
            error_type: Some("TypeError".into()),
            message: message.into(),
            stack: Some(format!("at {message}")),
            source: Some(source.to_string()),
            line,
            col: Some(10),
        }
    }

    #[test]
    fn test_record_and_get() {
        let store = new_store();
        record_errors(
            &store,
            "s1",
            "/preview/test/test.html",
            vec![err("boom", "http://x/test.html", Some(5))],
            1000,
        );
        let got = get_errors(&store, "s1");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].message, "boom");
        assert_eq!(got[0].count, 1);
        assert_eq!(got[0].page_url, "/preview/test/test.html");
    }

    #[test]
    fn test_aggregate_same_error_increments_count() {
        let store = new_store();
        let e = err("boom", "http://x/test.html", Some(5));
        record_errors(&store, "s1", "/preview/test.html", vec![e.clone()], 1000);
        record_errors(&store, "s1", "/preview/test.html", vec![e.clone()], 2000);
        let got = get_errors(&store, "s1");
        assert_eq!(got.len(), 1, "同错误应聚合为一组");
        assert_eq!(got[0].count, 2);
        assert_eq!(got[0].timestamp_ms, 1000, "保留首次时间");
    }

    #[test]
    fn test_different_errors_separate_groups() {
        let store = new_store();
        record_errors(
            &store,
            "s1",
            "/preview/test.html",
            vec![
                err("boomA", "http://x/a.js", None),
                err("boomB", "http://x/b.js", None),
            ],
            1000,
        );
        let got = get_errors(&store, "s1");
        assert_eq!(got.len(), 2);
        assert_ne!(got[0].message, got[1].message);
    }

    #[test]
    fn test_ring_capacity_truncates_oldest() {
        let store = new_store();
        // 插入超过上限的错误
        let mut batch = Vec::new();
        for i in 0..60 {
            batch.push(err(
                &format!("err{i}"),
                &format!("http://x/{i}.js"),
                Some(1),
            ));
        }
        record_errors(&store, "s1", "/preview/test.html", batch, 1000);
        let got = get_errors(&store, "s1");
        assert_eq!(got.len(), MAX_ERROR_GROUPS);
        // 保留的是最近 50 组（err10..err59 是 push_back 顺序，截断最旧的 0..9）
        assert!(!got.iter().any(|g| g.message == "err0"));
        assert!(got.iter().any(|g| g.message == "err59"));
    }

    #[test]
    fn test_get_empty_session() {
        let store = new_store();
        assert!(get_errors(&store, "nope").is_empty());
    }

    #[test]
    fn test_record_empty_errors_noop() {
        let store = new_store();
        record_errors(&store, "s1", "/preview/test.html", vec![], 1000);
        assert!(get_errors(&store, "s1").is_empty());
    }
}
