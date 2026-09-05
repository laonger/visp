use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// 预览抽屉信息：记录某 session 最近一次打开的预览页面。
#[derive(Debug, Clone)]
pub struct PreviewInfo {
    /// 预览页面路径（构建产物路径，如 index.html / test/test.html）
    pub path: String,
    /// 打开时间
    pub opened_at: Instant,
}

/// 单个 session 的进程级状态。
#[derive(Debug, Default)]
struct SessionEntry {
    /// 已构建的产物路径列表（供 read_file/grep 识别"这是构建产物"）
    built_outfiles: Vec<String>,
    /// 预览抽屉状态（供 get_test_results/get_browser_errors 判断页面是否打开）
    preview: Option<PreviewInfo>,
    /// DOM 契约连续违规计数（连续 3 次阻断构建）
    contract_streak: u32,
}

/// 进程级全局会话状态：以 session_id 为 key 的共享存储。
///
/// 通过 [`global()`] 获取单例。所有方法对空 session_id 直接 no-op / 返回空值
/// （工具单测场景没有真实 session）。
pub struct SessionState {
    inner: Mutex<HashMap<String, SessionEntry>>,
}

static GLOBAL: OnceLock<SessionState> = OnceLock::new();

/// 获取进程级全局会话状态单例。
pub fn global() -> &'static SessionState {
    GLOBAL.get_or_init(|| SessionState {
        inner: Mutex::new(HashMap::new()),
    })
}

impl SessionState {
    /// 构建产物登记（供 read_file/grep 识别"这是构建产物"）。重复登记同一路径去重。
    pub fn record_built_outfile(&self, session_id: &str, path: &str) {
        if session_id.is_empty() {
            return;
        }
        let mut map = self.inner.lock().unwrap();
        let entry = map.entry(session_id.to_string()).or_default();
        if !entry.built_outfiles.iter().any(|p| p == path) {
            entry.built_outfiles.push(path.to_string());
        }
    }

    /// 读取某 session 已登记的构建产物路径列表。
    pub fn built_outfiles(&self, session_id: &str) -> Vec<String> {
        if session_id.is_empty() {
            return Vec::new();
        }
        self.inner
            .lock()
            .unwrap()
            .get(session_id)
            .map(|e| e.built_outfiles.clone())
            .unwrap_or_default()
    }

    /// 标记预览抽屉打开（覆盖旧记录，opened_at 更新为当前时间）。
    pub fn mark_preview_open(&self, session_id: &str, path: &str) {
        if session_id.is_empty() {
            return;
        }
        let mut map = self.inner.lock().unwrap();
        let entry = map.entry(session_id.to_string()).or_default();
        entry.preview = Some(PreviewInfo {
            path: path.to_string(),
            opened_at: Instant::now(),
        });
    }

    /// 读取某 session 的预览抽屉状态。
    pub fn preview(&self, session_id: &str) -> Option<PreviewInfo> {
        if session_id.is_empty() {
            return None;
        }
        self.inner
            .lock()
            .unwrap()
            .get(session_id)
            .and_then(|e| e.preview.clone())
    }

    /// DOM 契约连续违规计数 +1，返回新计数。
    pub fn bump_contract_streak(&self, session_id: &str) -> u32 {
        if session_id.is_empty() {
            return 0;
        }
        let mut map = self.inner.lock().unwrap();
        let entry = map.entry(session_id.to_string()).or_default();
        entry.contract_streak += 1;
        entry.contract_streak
    }

    /// DOM 契约连续违规计数归零。
    pub fn reset_contract_streak(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let mut map = self.inner.lock().unwrap();
        if let Some(entry) = map.get_mut(session_id) {
            entry.contract_streak = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_state() -> SessionState {
        SessionState {
            inner: Mutex::new(HashMap::new()),
        }
    }

    #[test]
    fn record_and_read_built_outfiles() {
        let state = fresh_state();
        state.record_built_outfile("s1", "index.html");
        state.record_built_outfile("s1", "test/test.html");
        state.record_built_outfile("s1", "index.html"); // 重复登记去重
        assert_eq!(
            state.built_outfiles("s1"),
            vec!["index.html".to_string(), "test/test.html".to_string()]
        );
        // 其他 session 不受影响
        assert!(state.built_outfiles("other").is_empty());
    }

    #[test]
    fn preview_overwrite() {
        let state = fresh_state();
        assert!(state.preview("s1").is_none());
        state.mark_preview_open("s1", "index.html");
        let p1 = state.preview("s1").expect("预览应已记录");
        assert_eq!(p1.path, "index.html");
        state.mark_preview_open("s1", "test/test.html");
        let p2 = state.preview("s1").expect("预览应被覆盖");
        assert_eq!(p2.path, "test/test.html");
        assert!(p2.opened_at >= p1.opened_at);
    }

    #[test]
    fn contract_streak_bump_and_reset() {
        let state = fresh_state();
        assert_eq!(state.bump_contract_streak("s1"), 1);
        assert_eq!(state.bump_contract_streak("s1"), 2);
        assert_eq!(state.bump_contract_streak("s1"), 3);
        state.reset_contract_streak("s1");
        assert_eq!(state.bump_contract_streak("s1"), 1);
        // 不同 session 互不影响
        assert_eq!(state.bump_contract_streak("s2"), 1);
    }

    #[test]
    fn empty_session_is_noop() {
        let state = fresh_state();
        state.record_built_outfile("", "index.html");
        state.mark_preview_open("", "index.html");
        state.reset_contract_streak("");
        assert!(state.built_outfiles("").is_empty());
        assert!(state.preview("").is_none());
        assert_eq!(state.bump_contract_streak(""), 0);
    }

    #[test]
    fn global_returns_singleton() {
        let a = global();
        let b = global();
        assert!(std::ptr::eq(a, b));
    }
}
