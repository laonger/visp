//! POST /api/sessions/{id}/publish：游戏打包上传发布路由。

use std::time::Duration;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use serde_json::json;

use crate::http::AppState;
use visp_config::derive_upload_url;
use visp_daemon::publish::cover::{MAX_COVER_SIZE, find_cover};
use visp_daemon::publish::zip::build_game_zip;

/// 打包后 ZIP 大小上限（200MB）。
pub const MAX_ZIP_SIZE: usize = 200 * 1024 * 1024;

/// ZIP 大小预检：超过上限返回 Err。
pub fn ensure_zip_size_ok(len: usize) -> Result<(), String> {
    if len > MAX_ZIP_SIZE {
        return Err(format!(
            "游戏包过大（{len} bytes，上限 {MAX_ZIP_SIZE} bytes）"
        ));
    }
    Ok(())
}

/// 从 base_url 提取 scheme://host，与 relative_url 拼接为绝对 URL。
///
/// 例：base_url = `https://x.example.com/api` → host 为 `x.example.com`，
/// 与 `relative_url`（平台返回的相对 play/zip 路径）拼接。
pub fn resolve_play_url(base_url: &str, relative_url: &str) -> String {
    let (scheme, rest) = match base_url.split_once("://") {
        Some((s, r)) => (s, r),
        None => ("", base_url),
    };
    let host = rest.split('/').next().unwrap_or("");
    format!("{scheme}://{host}{relative_url}")
}

/// 封面后缀白名单
fn is_supported_cover_suffix(suffix: &str) -> bool {
    matches!(suffix, "png" | "jpg" | "jpeg" | "webp" | "gif")
}

/// 封面后缀 → MIME 类型
fn cover_mime(suffix: &str) -> &'static str {
    match suffix {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

/// 封面上传：multipart POST 到平台。
///
/// 成功返回平台 JSON；失败返回 (platform_status, platform_body)。
/// status 为 0 表示本地错误（网络/解析），非平台 HTTP 状态。
pub async fn upload_to_platform(
    client: &reqwest::Client,
    upload_url: &str,
    game_name: &str,
    zip_bytes: Vec<u8>,
    cover_bytes: Option<(Vec<u8>, &str)>, // (bytes, suffix) 后缀不含点
) -> Result<serde_json::Value, (u16, String)> {
    let mut form = reqwest::multipart::Form::new()
        .part(
            "game_name",
            reqwest::multipart::Part::text(game_name.to_string()),
        )
        .part(
            "zip_file",
            reqwest::multipart::Part::bytes(zip_bytes)
                .file_name("game.zip")
                .mime_str("application/zip")
                .map_err(|e| (0, format!("zip mime 解析失败: {e}")))?,
        );
    if let Some((bytes, suffix)) = cover_bytes {
        form = form.part(
            "cover",
            reqwest::multipart::Part::bytes(bytes)
                .file_name(format!("cover.{suffix}"))
                .mime_str(cover_mime(suffix))
                .map_err(|e| (0, format!("cover mime 解析失败: {e}")))?,
        );
    }

    let resp = client
        .post(upload_url)
        .multipart(form)
        .send()
        .await
        .map_err(|e| (0, format!("上传请求失败: {e}")))?;

    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| (0, format!("读取平台响应失败: {e}")))?;
    if !(200..300).contains(&status) {
        return Err((status, body));
    }
    serde_json::from_str(&body).map_err(|e| (0, format!("解析平台响应失败: {e}")))
}

/// POST /api/sessions/{id}/publish
pub async fn publish(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // 1. 查 session
    let session = state
        .session_mgr
        .get(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    // 2. 配置检查：发布功能依赖 [ggp] base_url，上传地址由 base_url 派生为
    //    `{base_url}/game/upload`（设计 §3.1）
    let base_url = state.ggp_base_url.as_deref().ok_or((
        StatusCode::BAD_REQUEST,
        "未配置 [ggp] base_url（发布功能未启用）".to_string(),
    ))?;
    let upload_url = derive_upload_url(base_url);

    // 3. 读 multipart 字段
    let mut game_name: Option<String> = None;
    let mut cover: Option<(String, Vec<u8>)> = None; // (filename, bytes)
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart error: {e}")))?
    {
        match field.name().unwrap_or("") {
            "game_name" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("read game_name: {e}")))?;
                if game_name.is_none() {
                    game_name = Some(text);
                }
            }
            "cover" if cover.is_none() => {
                let filename = field.file_name().unwrap_or("").to_string();
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("read cover: {e}")))?
                    .to_vec();
                cover = Some((filename, data));
            }
            _ => {}
        }
    }

    let game_name =
        game_name.ok_or((StatusCode::BAD_REQUEST, "缺少 game_name 字段".to_string()))?;
    let game_name = game_name.trim();
    if game_name.is_empty() || game_name.chars().count() > 120 {
        return Err((
            StatusCode::BAD_REQUEST,
            "game_name 长度必须为 1-120 字符".to_string(),
        ));
    }

    // 4. 封面解析（前置）：请求携带 cover 优先，否则自动查找；都没有 → 422
    let cover_bytes: Option<(Vec<u8>, String)> = if let Some((filename, data)) = cover {
        let suffix = std::path::Path::new(&filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .filter(|s| is_supported_cover_suffix(s))
            .ok_or((
                StatusCode::BAD_REQUEST,
                "封面格式不支持（仅支持 png/jpg/jpeg/webp/gif）".to_string(),
            ))?;
        if data.len() as u64 > MAX_COVER_SIZE {
            return Err((StatusCode::BAD_REQUEST, "封面图不能超过 10MB".to_string()));
        }
        Some((data, suffix))
    } else {
        let mut found = None;
        if let Some(path) = find_cover(&session.project_path) {
            let suffix = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| "png".to_string());
            let data = std::fs::read(&path).map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("read cover file: {e}"),
                )
            })?;
            found = Some((data, suffix));
        }
        found
    };
    let cover_bytes = cover_bytes.ok_or((
        StatusCode::UNPROCESSABLE_ENTITY,
        "COVER_REQUIRED: 未找到封面图，请选择一张封面图片".to_string(),
    ))?;

    // 5. 可运行性校验：index.html 存在于根或 dist/build/out/public/www
    const INDEX_DIRS: [&str; 6] = ["", "dist", "build", "out", "public", "www"];
    let runnable = INDEX_DIRS.iter().any(|d| {
        let base = if d.is_empty() {
            session.project_path.clone()
        } else {
            session.project_path.join(d)
        };
        base.join("index.html").is_file()
    });
    if !runnable {
        return Err((
            StatusCode::BAD_REQUEST,
            "游戏不可运行（缺少 index.html）".to_string(),
        ));
    }

    // 6. spawn_blocking 打包
    let project_path = session.project_path.clone();
    let zip_bytes = tokio::task::spawn_blocking(move || build_game_zip(&project_path))
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("zip task 失败: {e}"),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("打包失败: {e}")))?;

    // 7. 大小预检
    ensure_zip_size_ok(zip_bytes.len()).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // 8. 独立上传客户端（超时 300s）
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("构建上传客户端失败: {e}"),
            )
        })?;

    // 9. multipart 上传 + 错误归一
    let (cover_data, cover_suffix) = cover_bytes;
    let cover_arg = Some((cover_data, cover_suffix.as_str()));
    let resp = upload_to_platform(&client, &upload_url, game_name, zip_bytes, cover_arg)
        .await
        .map_err(|(pstatus, pbody)| {
            let msg = if pstatus == 0 {
                pbody
            } else {
                format!("platform error {pstatus}: {pbody}")
            };
            (StatusCode::BAD_GATEWAY, msg)
        })?;

    // 成功返回：提取字段，playUrl/zipUrl 绝对化
    let play_url = resp
        .get("playUrl")
        .and_then(|v| v.as_str())
        .map(|u| resolve_play_url(base_url, u))
        .unwrap_or_default();
    let zip_url = resp
        .get("zipUrl")
        .and_then(|v| v.as_str())
        .map(|u| resolve_play_url(base_url, u))
        .unwrap_or_default();
    let out = json!({
        "gameId": resp.get("gameId"),
        "name": resp.get("name"),
        "playUrl": play_url,
        "zipUrl": zip_url,
        "createdAt": resp.get("createdAt"),
    });
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::sync::RwLock;
    use visp_agent::orchestrator::{CancelSignal, ClientMessage};
    use visp_config::LlmConfig;
    use visp_core::session::{InMemorySessionStore, SessionManager};
    use visp_mcp::manager::McpManager;

    use crate::http::PendingCaptures;
    use crate::http::PendingQueries;
    use crate::http::event_hub::EventHub;

    /// 本地起一个 axum 假平台，返回 base_url 和 server task handle。
    async fn start_fake_platform(router: axum::Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, router.into_make_service())
                .await
                .unwrap();
        });
        (format!("http://{addr}"), handle)
    }

    /// 测试用 HTTP 客户端：禁用系统代理。
    /// `reqwest::Client::new()` 会读取 HTTP(S)_PROXY 环境变量，代理会拦截
    /// 对本地 mock server 的请求导致 "error sending request" 连接失败。
    fn no_proxy_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn zip_size_ok_at_limit() {
        assert!(ensure_zip_size_ok(MAX_ZIP_SIZE).is_ok());
    }

    #[test]
    fn zip_size_err_over_limit() {
        assert!(ensure_zip_size_ok(MAX_ZIP_SIZE + 1).is_err());
    }

    #[test]
    fn derived_upload_url_appends_game_upload() {
        assert_eq!(
            derive_upload_url("https://x.example.com/api"),
            "https://x.example.com/api/game/upload"
        );
        // 尾斜杠归一
        assert_eq!(
            derive_upload_url("https://x.example.com/api/"),
            "https://x.example.com/api/game/upload"
        );
    }

    #[test]
    fn resolve_play_url_from_base_url() {
        let url = resolve_play_url(
            "https://x.example.com/api",
            "/api/game/uploads/abc/assets/index.html",
        );
        assert_eq!(
            url,
            "https://x.example.com/api/game/uploads/abc/assets/index.html"
        );
    }

    #[test]
    fn resolve_play_url_localhost_with_port() {
        let url = resolve_play_url("http://127.0.0.1:8000/api", "/api/x");
        assert_eq!(url, "http://127.0.0.1:8000/api/x");
    }

    #[tokio::test]
    async fn upload_success_returns_platform_json() {
        let router = axum::Router::new().route(
            "/api/game/upload",
            axum::routing::post(|mut m: axum::extract::Multipart| async move {
                while m.next_field().await.unwrap().is_some() {}
                axum::Json(json!({
                    "gameId": "g123",
                    "name": "My Game",
                    "playUrl": "/api/game/uploads/abc/assets/index.html",
                    "zipUrl": "/api/game/uploads/abc/game.zip",
                    "createdAt": "2024-01-01T00:00:00Z",
                }))
            }),
        );
        let (base, handle) = start_fake_platform(router).await;
        let client = no_proxy_client();
        let res = upload_to_platform(
            &client,
            &format!("{base}/api/game/upload"),
            "My Game",
            b"zip".to_vec(),
            None,
        )
        .await;
        handle.abort();
        let json = res.unwrap();
        assert_eq!(json["gameId"], "g123");
        assert_eq!(json["name"], "My Game");
        assert_eq!(json["playUrl"], "/api/game/uploads/abc/assets/index.html");
    }

    #[tokio::test]
    async fn upload_platform_413_returns_err() {
        let router = axum::Router::new().route(
            "/upload",
            axum::routing::post(|mut m: axum::extract::Multipart| async move {
                while m.next_field().await.unwrap().is_some() {}
                (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "too large")
            }),
        );
        let (base, handle) = start_fake_platform(router).await;
        let client = no_proxy_client();
        let res =
            upload_to_platform(&client, &format!("{base}/upload"), "g", b"x".to_vec(), None).await;
        handle.abort();
        assert_eq!(res.unwrap_err(), (413, "too large".to_string()));
    }

    #[tokio::test]
    async fn upload_sends_correct_multipart_fields() {
        type ReceivedFields = (String, Vec<u8>, Vec<u8>);
        let received: Arc<tokio::sync::Mutex<Option<ReceivedFields>>> =
            Arc::new(Default::default());
        let rx = received.clone();
        let router = axum::Router::new().route(
            "/upload",
            axum::routing::post(move |mut m: axum::extract::Multipart| async move {
                let mut name = None;
                let mut zip = None;
                let mut cover = None;
                while let Some(field) = m.next_field().await.unwrap() {
                    match field.name().unwrap_or("") {
                        "game_name" => name = Some(field.text().await.unwrap()),
                        "zip_file" => zip = Some(field.bytes().await.unwrap().to_vec()),
                        "cover" => cover = Some(field.bytes().await.unwrap().to_vec()),
                        _ => {}
                    }
                }
                *rx.lock().await = Some((name.unwrap(), zip.unwrap(), cover.unwrap()));
                axum::Json(json!({ "ok": true }))
            }),
        );
        let (base, handle) = start_fake_platform(router).await;
        let client = no_proxy_client();
        let res = upload_to_platform(
            &client,
            &format!("{base}/upload"),
            "my game",
            b"zipdata".to_vec(),
            Some((b"coverdata".to_vec(), "png")),
        )
        .await;
        assert!(res.is_ok());
        handle.abort();
        let (name, zip, cover) = received.lock().await.take().unwrap();
        assert_eq!(name, "my game");
        assert_eq!(zip, b"zipdata".to_vec());
        assert_eq!(cover, b"coverdata".to_vec());
    }

    /// 测试用 AppState（ggp_base_url 可配），同时返回 session_mgr 以便创建 session。
    fn test_state(ggp_base_url: Option<String>) -> (AppState, Arc<SessionManager>) {
        let (_event_tx, event_rx) =
            tokio::sync::mpsc::channel::<visp_core::agent::AgentEventFrame>(16);
        let pending: PendingQueries = Arc::new(Mutex::new(HashMap::new()));
        let session_mgr = Arc::new(SessionManager::new(InMemorySessionStore::new()));
        let (client_tx, _client_rx) = tokio::sync::mpsc::channel::<ClientMessage>(64);
        let (cancel_tx, _cancel_rx) = tokio::sync::mpsc::channel::<CancelSignal>(64);
        let state = AppState {
            session_mgr: session_mgr.clone(),
            client_tx,
            cancel_tx,
            event_hub: EventHub::new(event_rx, pending.clone(), PendingCaptures::default()),
            pending_queries: pending,
            pending_captures: PendingCaptures::default(),
            model_configs: Arc::new(Vec::new()),
            available_models: Arc::new(Vec::new()),
            model_config_keys: Arc::new(Vec::new()),
            default_llm_config_extra: Arc::new(HashMap::new()),
            codegraphs: Arc::new(RwLock::new(HashMap::new())),
            start_time: std::time::Instant::now(),
            mcp_manager: Arc::new(McpManager::new(Vec::new())),
            ggp_base_url,
            ggp_timeout_secs: 5,
            ggp_cache_secs: 300,
            update_cache: Arc::new(Mutex::new(None)),
            test_results: visp_core::new_test_results_store(),
            js_errors: visp_core::new_js_error_store(),
        };
        (state, session_mgr)
    }

    /// 手工构造 multipart 请求体（game_name + 一张最小封面）。
    fn multipart_publish_body() -> (String, Vec<u8>) {
        const BOUNDARY: &str = "X-TEST-BOUNDARY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"game_name\"\r\n\r\nMy Game\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"cover\"; filename=\"cover.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"fake-png-bytes");
        body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
        (format!("multipart/form-data; boundary={BOUNDARY}"), body)
    }

    #[tokio::test]
    async fn publish_disabled_without_base_url() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let (state, session_mgr) = test_state(None);
        let project = tempfile::tempdir().unwrap();
        let session = session_mgr
            .create(project.path(), LlmConfig::default())
            .unwrap();

        let (content_type, body) = multipart_publish_body();
        let app = crate::http::routes::build_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/sessions/{}/publish", session.id))
                    .header("content-type", content_type)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(
            text.contains("未配置") && text.contains("base_url"),
            "unexpected body: {text}"
        );
    }

    #[tokio::test]
    async fn publish_uses_derived_upload_url() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        // mock 上游：记录收到的请求路径，返回相对 playUrl/zipUrl
        let hit_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = hit_paths.clone();
        let router = axum::Router::new().route(
            "/game/upload",
            axum::routing::post(
                move |uri: axum::http::Uri, mut m: axum::extract::Multipart| {
                    let recorder = recorder.clone();
                    async move {
                        while m.next_field().await.unwrap().is_some() {}
                        recorder.lock().unwrap().push(uri.path().to_string());
                        axum::Json(json!({
                            "gameId": "g1",
                            "name": "My Game",
                            "playUrl": "/game/uploads/abc/assets/index.html",
                            "zipUrl": "/game/uploads/abc/game.zip",
                            "createdAt": "2024-01-01T00:00:00Z",
                        }))
                    }
                },
            ),
        );
        let (base, handle) = start_fake_platform(router).await;

        let (state, session_mgr) = test_state(Some(base.clone()));
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("index.html"), "<html></html>").unwrap();
        let session = session_mgr
            .create(project.path(), LlmConfig::default())
            .unwrap();

        let (content_type, body) = multipart_publish_body();
        let app = crate::http::routes::build_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/sessions/{}/publish", session.id))
                    .header("content-type", content_type)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let out: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        handle.abort();

        // 上传请求打到 {base_url}/game/upload
        assert_eq!(*hit_paths.lock().unwrap(), vec!["/game/upload".to_string()]);
        // play/zip 地址基于 base_url 的 scheme://host 绝对化
        assert_eq!(
            out["playUrl"],
            format!("{base}/game/uploads/abc/assets/index.html")
        );
        assert_eq!(out["zipUrl"], format!("{base}/game/uploads/abc/game.zip"));
    }
}
