//! GET /api/client-version/latest：升级检查代理路由（设计 §3.2）。
//!
//! 转发到 ggp 服务端 `{base_url}/client-version/latest?current_version=...`，
//! 进程内缓存 `cache_secs` 秒；`ggp.base_url` 未配置或上游失败时返回空态 200，
//! 使前端逻辑单轨化（"检查失败"与"无版本"对前端是同一形态）。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::AppState;

/// 空态响应：全 null + `needs_update: false`（与 ggp 文档字段结构一致）。
pub fn empty_state() -> Value {
    json!({
        "version": null,
        "download_url": null,
        "release_notes": null,
        "force_update": false,
        "needs_update": false,
    })
}

#[derive(Debug, Deserialize)]
pub struct LatestParams {
    /// 显式传入的当前版本（调试/测试用）；缺省用 daemon 编译期版本
    pub current_version: Option<String>,
}

/// GET /api/client-version/latest
pub async fn latest(
    State(state): State<AppState>,
    Query(params): Query<LatestParams>,
) -> Json<Value> {
    let value = fetch_latest(
        state.ggp_base_url.as_deref(),
        state.ggp_timeout_secs,
        state.ggp_cache_secs,
        &state.update_cache,
        params.current_version.as_deref(),
    )
    .await;
    Json(value)
}

/// 核心逻辑：查缓存 / 请求上游 / 失败归一为空态。
///
/// 显式传入 `current_version` 时跳过缓存（读写都跳过），避免把"为调试指定版本"
/// 的响应污染默认版本缓存；上游失败不写缓存。
pub async fn fetch_latest(
    base_url: Option<&str>,
    timeout_secs: u64,
    cache_secs: u64,
    cache: &Mutex<Option<(Instant, Value)>>,
    explicit_version: Option<&str>,
) -> Value {
    let Some(base) = base_url else {
        return empty_state();
    };
    let use_cache = explicit_version.is_none();

    if use_cache {
        let hit = {
            let guard = lock_cache(cache);
            guard.as_ref().and_then(|(at, value)| {
                (at.elapsed() < Duration::from_secs(cache_secs)).then(|| value.clone())
            })
        };
        if let Some(value) = hit {
            return value;
        }
    }

    let base = base.trim_end_matches('/');
    let mut url = match reqwest::Url::parse(&format!("{base}/client-version/latest")) {
        Ok(url) => url,
        Err(e) => {
            tracing::warn!(base = %base, error = %e, "client-version: 非法 base_url，返回空态");
            return empty_state();
        }
    };
    let current_version = explicit_version.unwrap_or(env!("CARGO_PKG_VERSION"));
    url.query_pairs_mut()
        .append_pair("current_version", current_version);

    let client = match reqwest::Client::builder()
        // 设计要求：绕过系统代理，避免干扰本地/内网请求
        .no_proxy()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
    {
        Ok(client) => client,
        Err(e) => {
            tracing::warn!(error = %e, "client-version: 构建 reqwest 客户端失败，返回空态");
            return empty_state();
        }
    };

    let resp = match client.get(url.clone()).send().await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(url = %url, error = %e, "client-version: 请求 ggp 失败，返回空态");
            return empty_state();
        }
    };

    let status = resp.status();
    if status != reqwest::StatusCode::OK {
        tracing::warn!(url = %url, %status, "client-version: ggp 返回非 200，返回空态");
        return empty_state();
    }

    let body = match resp.text().await {
        Ok(body) => body,
        Err(e) => {
            tracing::warn!(url = %url, error = %e, "client-version: 读取 ggp 响应失败，返回空态");
            return empty_state();
        }
    };

    match serde_json::from_str::<Value>(&body) {
        Ok(value) => {
            if use_cache {
                *lock_cache(cache) = Some((Instant::now(), value.clone()));
            }
            value
        }
        Err(e) => {
            tracing::warn!(url = %url, error = %e, "client-version: 解析 ggp 响应 JSON 失败，返回空态");
            empty_state()
        }
    }
}

/// 短临界区加锁；互斥量中毒时取回内部值继续（缓存无需强一致）。
fn lock_cache<'a>(
    cache: &'a Mutex<Option<(Instant, Value)>>,
) -> std::sync::MutexGuard<'a, Option<(Instant, Value)>> {
    cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::body::Body;
    use axum::extract::{Query, State};
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::sync::RwLock;
    use tower::ServiceExt;
    use visp_agent::orchestrator::{CancelSignal, ClientMessage};
    use visp_codegraph::CodeGraph;
    use visp_core::session::{InMemorySessionStore, SessionManager};
    use visp_mcp::manager::McpManager;

    use crate::http::event_hub::EventHub;
    use crate::http::{AppState, PendingCaptures, PendingQueries};

    use super::{empty_state, fetch_latest};

    #[test]
    fn empty_state_shape() {
        let value = empty_state();
        assert_eq!(value["version"], Value::Null);
        assert_eq!(value["download_url"], Value::Null);
        assert_eq!(value["release_notes"], Value::Null);
        assert_eq!(value["force_update"], json!(false));
        assert_eq!(value["needs_update"], json!(false));
        assert_eq!(value.as_object().unwrap().len(), 5);
    }

    // ---------- mock 上游 ----------

    #[derive(Clone, Default)]
    struct MockState {
        hits: Arc<AtomicUsize>,
        last_current_version: Arc<Mutex<Option<String>>>,
    }

    /// mock 上游：记录命中次数与收到的 current_version，返回固定 new-version 响应。
    async fn mock_handler(
        State(state): State<MockState>,
        Query(params): Query<HashMap<String, String>>,
    ) -> Json<Value> {
        state.hits.fetch_add(1, Ordering::SeqCst);
        *state.last_current_version.lock().unwrap() = params.get("current_version").cloned();
        Json(json!({
            "version": "0.6.0",
            "download_url": "https://example.com/visp-0.6.0.dmg",
            "release_notes": "fixes",
            "force_update": false,
            "needs_update": true,
        }))
    }

    async fn mock_error_handler() -> StatusCode {
        StatusCode::INTERNAL_SERVER_ERROR
    }

    /// 起临时端口 mock 上游，返回 base_url。
    async fn spawn_mock(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{addr}")
    }

    async fn spawn_version_mock() -> (String, MockState) {
        let state = MockState::default();
        let router = Router::new()
            .route("/client-version/latest", get(mock_handler))
            .with_state(state.clone());
        let base = spawn_mock(router).await;
        (base, state)
    }

    // ---------- AppState fixture ----------

    fn test_state(ggp_base_url: Option<String>, ggp_cache_secs: u64) -> AppState {
        let (_event_tx, event_rx) =
            tokio::sync::mpsc::channel::<visp_core::agent::AgentEventFrame>(16);
        let pending: PendingQueries = Arc::new(Mutex::new(HashMap::new()));
        let (client_tx, _client_rx) = tokio::sync::mpsc::channel::<ClientMessage>(64);
        let (cancel_tx, _cancel_rx) = tokio::sync::mpsc::channel::<CancelSignal>(64);
        AppState {
            session_mgr: Arc::new(SessionManager::new(InMemorySessionStore::new())),
            client_tx,
            cancel_tx,
            event_hub: EventHub::new(event_rx, pending.clone(), PendingCaptures::default()),
            pending_queries: pending,
            pending_captures: PendingCaptures::default(),
            model_configs: Arc::new(Vec::new()),
            available_models: Arc::new(Vec::new()),
            model_config_keys: Arc::new(Vec::new()),
            default_llm_config_extra: Arc::new(HashMap::new()),
            codegraphs: Arc::new(RwLock::new(HashMap::<String, Arc<CodeGraph>>::new())),
            start_time: std::time::Instant::now(),
            mcp_manager: Arc::new(McpManager::new(Vec::new())),
            ggp_base_url,
            ggp_timeout_secs: 5,
            ggp_cache_secs,
            update_cache: Arc::new(Mutex::new(None)),
            test_results: visp_core::new_test_results_store(),
            js_errors: visp_core::new_js_error_store(),
        }
    }

    /// 通过完整 router 打请求，返回 (status, json body)。
    async fn call_route(state: AppState, uri: &str) -> (StatusCode, Value) {
        let app = crate::http::routes::build_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        (status, value)
    }

    fn assert_empty(value: &Value) {
        assert_eq!(value, &empty_state());
    }

    #[tokio::test]
    async fn route_returns_empty_when_base_url_none() {
        let (status, value) = call_route(test_state(None, 300), "/api/client-version/latest").await;
        assert_eq!(status, StatusCode::OK);
        assert_empty(&value);
    }

    #[tokio::test]
    async fn route_proxies_upstream() {
        let (base, mock) = spawn_version_mock().await;
        let (status, value) =
            call_route(test_state(Some(base), 300), "/api/client-version/latest").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["version"], json!("0.6.0"));
        assert_eq!(value["needs_update"], json!(true));
        assert_eq!(
            value["download_url"],
            json!("https://example.com/visp-0.6.0.dmg")
        );
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            mock.last_current_version.lock().unwrap().as_deref(),
            Some(env!("CARGO_PKG_VERSION")),
        );
    }

    #[tokio::test]
    async fn route_cache_hit() {
        let (base, mock) = spawn_version_mock().await;
        let state = test_state(Some(base), 3600);

        let (_s1, v1) = call_route(state.clone(), "/api/client-version/latest").await;
        let (_s2, v2) = call_route(state, "/api/client-version/latest").await;

        assert_eq!(v1["version"], json!("0.6.0"));
        assert_eq!(v2["version"], json!("0.6.0"));
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1, "第二次应命中缓存");
    }

    #[tokio::test]
    async fn route_upstream_error_empty_state() {
        let router = Router::new().route("/client-version/latest", get(mock_error_handler));
        let base = spawn_mock(router).await;

        let (status, value) =
            call_route(test_state(Some(base), 300), "/api/client-version/latest").await;
        assert_eq!(status, StatusCode::OK);
        assert_empty(&value);
    }

    #[tokio::test]
    async fn route_explicit_current_version_override() {
        let (base, mock) = spawn_version_mock().await;
        let (status, value) = call_route(
            test_state(Some(base), 300),
            "/api/client-version/latest?current_version=9.9.9",
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["version"], json!("0.6.0"));
        assert_eq!(
            mock.last_current_version.lock().unwrap().as_deref(),
            Some("9.9.9"),
        );
    }

    #[tokio::test]
    async fn fetch_latest_failure_does_not_write_cache() {
        let cache: Mutex<Option<(std::time::Instant, Value)>> = Mutex::new(None);
        // 端口 1 必然连接失败 → 空态且不写缓存
        let value = fetch_latest(Some("http://127.0.0.1:1"), 1, 300, &cache, None).await;
        assert_eq!(value, empty_state());
        assert!(cache.lock().unwrap().is_none());
    }
}
