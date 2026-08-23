use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use visp_core::js_errors::{JsErrorInput, record_errors};

use crate::http::AppState;

/// POST /api/sessions/{id}/js-errors
///
/// 接收 ERROR_BRIDGE 从页面独立上报的 JS 错误（与测试结果上报解耦，页面崩溃也能上报）。
/// 用 Bytes + 手动 serde 解析：容错任意 Content-Type（sendBeacon 曾发 text/plain 被 Json extractor 拒 415）。
#[derive(Deserialize)]
pub struct JsErrorReport {
    /// 发生错误的页面（如 /api/sessions/xxx/preview/test/test.html）
    #[serde(default)]
    pub page_url: String,
    /// 错误列表（防抖合并，1~50 条）
    pub errors: Vec<JsErrorInput>,
}

pub async fn submit(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    let report: JsErrorReport = serde_json::from_slice(&body).map_err(|e| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("invalid js-errors payload: {e}"),
        )
    })?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    tracing::info!(
        session_id = %session_id,
        count = report.errors.len(),
        "received js errors"
    );
    record_errors(
        &state.js_errors,
        &session_id,
        &report.page_url,
        report.errors,
        now,
    );
    Ok(StatusCode::OK)
}

/// GET /api/sessions/{id}/js-errors
///
/// 返回该 session 的聚合错误（按时间倒序）。仅供调试/前端查询；
/// agent 工具 get_browser_errors 直读共享 store，不走本端点。
pub async fn get_errors(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Json<Vec<visp_core::js_errors::JsError>> {
    let errors = visp_core::js_errors::get_errors(&state.js_errors, &session_id);
    Json(errors)
}
