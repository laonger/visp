pub mod dto;
pub mod event;
pub mod event_hub;
pub mod routes;
pub mod ws;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::sync::{mpsc, RwLock};
use visp_agent::orchestrator::CancelSignal;
use visp_agent::orchestrator::ClientMessage;
use visp_codegraph::CodeGraph;
use visp_core::agent::UserQueryResult;

use visp_core::session::SessionManager;
use visp_mcp::manager::McpManager;

use crate::config::LlmModelConfig;

/// CodeGraph map: project_path -> CodeGraph instance
pub type CodeGraphMap = Arc<RwLock<std::collections::HashMap<String, Arc<CodeGraph>>>>;

/// 共享 pending_queries：query_id -> mpsc::Sender
/// EventHub 提取 UserQuery 的 respond sender 后存入此表，
/// WS inbound task 收到 UserResponse 时从此表取出 sender 直达等待中的 agent loop
/// （与 gRPC 的 route_daemon_user_response 同构；未命中回退 ClientMessage::UserQueryResponse）。
pub type PendingQueries =
    Arc<Mutex<std::collections::HashMap<String, mpsc::Sender<UserQueryResult>>>>;

/// 共享 pending_captures：request_id -> mpsc::Sender
/// EventHub 提取 CaptureGamePreview 的 sender 后存入此表，
/// WS inbound task 收到 CaptureResponse 时从此表取出 sender 回传截图路径。
pub type PendingCaptures =
    Arc<Mutex<std::collections::HashMap<String, mpsc::Sender<Result<String, String>>>>>;

/// HTTP/WS server 共享的应用状态。
///
/// gRPC service 和 axum handler 各自持有 AppState 的 clone，
/// 访问同一份内部组件（SessionManager、Orchestrator 通道等）。
#[derive(Clone)]
pub struct AppState {
    pub session_mgr: Arc<SessionManager>,
    pub client_tx: mpsc::Sender<ClientMessage>,
    #[allow(dead_code)]
    pub cancel_tx: mpsc::Sender<CancelSignal>,
    pub event_hub: Arc<event_hub::EventHub>,
    pub pending_queries: PendingQueries,
    pub pending_captures: PendingCaptures,
    pub model_configs: Arc<Vec<LlmModelConfig>>,
    pub available_models: Arc<Vec<String>>,
    pub model_config_keys: Arc<Vec<String>>,
    pub default_llm_config_extra: Arc<std::collections::HashMap<String, String>>,
    #[allow(dead_code)]
    pub codegraphs: CodeGraphMap,
    pub start_time: Instant,
    #[allow(dead_code)]
    pub mcp_manager: Arc<McpManager>,
    /// [publish] upload_url：平台上传接口地址（None = 未配置发布功能）
    pub publish_upload_url: Option<String>,
    /// `[ggp] base_url`：ggp 服务端基址（None = 升级检查功能关闭，设计 §3.2）
    pub ggp_base_url: Option<String>,
    /// `[ggp] timeout_secs`：请求 ggp 的超时秒数
    pub ggp_timeout_secs: u64,
    /// `[ggp] cache_secs`：版本检查进程内缓存时长（秒）
    pub ggp_cache_secs: u64,
    /// 版本检查进程内缓存：(写入时间, 上游响应 JSON)；None = 尚未成功获取
    pub update_cache: Arc<Mutex<Option<(Instant, serde_json::Value)>>>,
    /// 浏览器测试结果存储（按 session_id 索引）
    pub test_results: visp_core::TestResultsStore,
    /// 浏览器 JS 错误存储（按 session_id 索引）
    pub js_errors: visp_core::JsErrorStore,
}

/// 构建 axum Router 和启动 HTTP server
pub async fn start_http_server(
    state: AppState,
    addr: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let app = routes::build_router(state);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(http_addr = %addr, "starting HTTP/WS server");

    axum::serve(listener, app.into_make_service()).await?;

    Ok(())
}
