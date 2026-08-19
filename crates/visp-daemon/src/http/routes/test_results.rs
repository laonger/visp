use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use visp_core::TestResults;

use crate::http::AppState;

/// POST /api/sessions/{id}/test/results
///
/// 接收注入 JS 从 test/test.html 回传的测试结果。
pub async fn submit(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Json(results): Json<TestResults>,
) -> Result<StatusCode, (StatusCode, String)> {
    tracing::info!(
        session_id = %session_id,
        passed = ?results.passed,
        failed = ?results.failed,
        errors = results.errors.len(),
        timeout = results.timeout,
        "received test results"
    );
    state
        .test_results
        .lock()
        .unwrap()
        .insert(session_id, results);
    Ok(StatusCode::OK)
}

/// GET /api/sessions/{id}/test/results
///
/// 返回最近一次测试结果（供 agent 工具或前端查询）。
pub async fn get_results(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Json<Option<TestResults>> {
    let results = state
        .test_results
        .lock()
        .unwrap()
        .get(&session_id)
        .cloned();
    Json(results)
}
