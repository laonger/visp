use std::path::Path as StdPath;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::SinkExt;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::http::AppState;

/// Serve a static file from the session's project directory for game preview.
///
/// GET /api/sessions/:session_id/preview/*path
///
/// The path is relative to the session's `project_path`. Only files within
/// the project directory are served (path traversal is blocked).
pub async fn preview_file(
    State(state): State<AppState>,
    Path((session_id, file_path)): Path<(String, String)>,
) -> Result<Response, (StatusCode, String)> {
    // Look up the session to get its project_path
    let session = state
        .session_mgr
        .get(&session_id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    let project_path = session.project_path.clone();
    drop(session);

    // Resolve the requested file path relative to project_path
    let requested = if file_path.is_empty() || file_path == "/" {
        project_path.join("index.html")
    } else {
        // Strip leading slashes
        let clean = file_path.trim_start_matches('/');
        project_path.join(clean)
    };

    // Canonicalize and verify the path is within project_path (prevent traversal)
    let canon_project = project_path
        .canonicalize()
        .map_err(|_| (StatusCode::NOT_FOUND, "project path not found".into()))?;
    let canon_requested = requested
        .canonicalize()
        .map_err(|_| (StatusCode::NOT_FOUND, "file not found".into()))?;

    if !canon_requested.starts_with(&canon_project) {
        return Err((
            StatusCode::FORBIDDEN,
            "path outside project directory".into(),
        ));
    }

    if !canon_requested.is_file() {
        return Err((StatusCode::NOT_FOUND, "file not found".into()));
    }

    // Read file content
    let content = tokio::fs::read(&canon_requested).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to read file".into(),
        )
    })?;

    // Determine content type
    let content_type = mime_type(&canon_requested);

    // For HTML, inject the capture bridge so the game page can answer
    // cross-origin screenshot requests. Skip on non-UTF-8 to avoid
    // corrupting binary-ish content.
    let content = if content_type.starts_with("text/html") {
        match std::str::from_utf8(&content) {
            Ok(text) => {
                // 统一注入：固定顺序 cap → err → test（见 inject_bridges）
                let html = inject_bridges(text, &session_id, file_path.starts_with("test/"));
                html.into_bytes()
            }
            Err(_) => content,
        }
    } else {
        content
    };

    // Build response
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate"),
        ],
        content,
    )
        .into_response())
}

/// Native JS injected into served HTML to enable cross-origin screenshots.
///
/// The parent page (Tauri) and the preview iframe are cross-origin, so the
/// game page listens for a `postMessage` request of type `visp-capture` and
/// replies with the data URL of the largest canvas (or a fallback snapshot).
const CAPTURE_BRIDGE_SCRIPT: &str = r#"<script>
(function() {
  // visp 截图桥：父页面（可能跨域）通过 postMessage 请求截图。
  window.addEventListener('message', function(e) {
    if (!e.data || e.data.type !== 'visp-capture') return;
    var result = { type: 'visp-capture-result' };
    try {
      var canvases = Array.prototype.slice.call(document.querySelectorAll('canvas'));
      if (canvases.length > 0) {
        canvases.sort(function(a, b) { return b.width * b.height - a.width * a.height; });
        result.dataUrl = canvases[0].toDataURL('image/png');
      } else {
        // 无 canvas：整页快照（真实渲染，含文字/布局/错误条），而非假图。
        // 等待 DOM 就绪（最多 3s），避免在加载中截到空白。
        var deadline = Date.now() + 3000;
        (function waitReady() {
          if (document.readyState === 'complete' || Date.now() >= deadline) {
            capturePageSnapshot(result);
          } else {
            setTimeout(waitReady, 100);
          }
        })();
        return; // 快照完成后再 postMessage
      }
    } catch (err) {
      result.error = String(err && err.message || err);
    }
    if (e.source && e.source.postMessage) e.source.postMessage(result, '*');
  });

  function capturePageSnapshot(result) {
    try {
      var w = Math.max(document.documentElement.clientWidth, document.body ? document.body.scrollWidth : 0, 640);
      var h = Math.max(document.documentElement.clientHeight, document.body ? document.body.scrollHeight : 0, 400);
      w = Math.min(w, 1280); h = Math.min(h, 720);
      var c = document.createElement('canvas');
      c.width = w; c.height = h;
      var ctx = c.getContext('2d');
      // 底色按页面实际背景（从 body/computed style 取，失败回退深色）
      var bg = '#000';
      try {
        var bs = getComputedStyle(document.body);
        if (bs.backgroundColor && bs.backgroundColor !== 'rgba(0, 0, 0, 0)' && bs.backgroundColor !== 'transparent') bg = bs.backgroundColor;
      } catch (_) {}
      ctx.fillStyle = bg; ctx.fillRect(0, 0, w, h);

      // SVG foreignObject 渲染整页 DOM（dom-to-image 技巧，无第三方库）。
      // 跨域 iframe 内容会留空，但本页文字/布局/背景/诊断条可截到。
      try {
        var xml = new XMLSerializer().serializeToString(document);
        var data = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(
          '<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + h + '">' +
          '<foreignObject width="100%" height="100%">' + xml + '</foreignObject></svg>'
        );
        var img = new Image();
        img.onload = function() { ctx.drawImage(img, 0, 0, w, h); result.dataUrl = c.toDataURL('image/png'); post(); };
        img.onerror = function() { textSnapshot(result, c, ctx); };
        img.src = data;
        return;
      } catch (_) { textSnapshot(result, c, ctx); return; }
    } catch (err) {
      result.error = String(err && err.message || err);
      post();
    }
  }

  // 文本兜底：SVG 渲染不可用时，把页面可见文本（标题/诊断条/错误信息）画出来
  function textSnapshot(result, c, ctx) {
    try {
      ctx.fillStyle = '#eee'; ctx.font = '16px sans-serif';
      var text = (document.title || 'page').slice(0, 60);
      ctx.fillText(text, 16, 32);
      var bodyText = (document.body && document.body.innerText || '').slice(0, 2000);
      if (bodyText) {
        var lines = bodyText.split('\n').slice(0, 20);
        for (var i = 0; i < lines.length; i++) {
          ctx.fillText(lines[i].slice(0, 100), 16, 60 + i * 20);
        }
      }
      result.dataUrl = c.toDataURL('image/png');
    } catch (err) {
      result.error = String(err && err.message || err);
    }
    post();
  }

  function post() {
    try { if (e.source && e.source.postMessage) e.source.postMessage(result, '*'); } catch (_) {}
  }
})();
</script>"#;

/// JS injected into all preview pages to capture runtime JS errors and POST
/// them to the daemon independently of test-result reporting.
///
/// - Captures: window 'error', console.error, unhandledrejection (with stack).
/// - Local queue capped at 50 entries (force-flush to avoid huge bodies).
/// - Debounced ~500ms; `pagehide` flushes via navigator.sendBeacon (survives unload,
///   which is the real loss path when the agent switches preview pages).
/// - Fully defensive: all try/catch, fetch failures silent, never calls
///   console.error itself (prevents self-recursive capture).
/// - session_id placeholder replaced by daemon (`__VISP_SESSION_ID__`).
const ERROR_BRIDGE_SCRIPT: &str = r#"<script>
(function() {
  var queue = [];
  var timer = null;
  var sessionId = '__VISP_SESSION_ID__';
  var pageUrl = location.pathname + location.search;

  function pushError(o) { queue.push(o); if (queue.length >= 50) flush(); else schedule(); }
  function schedule() { if (timer) return; timer = setTimeout(flush, 500); }
  function flush() {
    if (timer) { clearTimeout(timer); timer = null; }
    if (queue.length === 0) return;
    var batch = queue; queue = [];
    try {
      var body = JSON.stringify({ page_url: pageUrl, errors: batch });
      if (navigator.sendBeacon) {
        // Blob 带 type：sendBeacon 默认 Content-Type 是 text/plain，
        // 后端 axum Json extractor 要求 application/json，否则 415 拒绝（历史 bug：错误上报一直静默失败）
        navigator.sendBeacon('/api/sessions/' + sessionId + '/js-errors', new Blob([body], { type: 'application/json' }));
      } else {
        fetch('/api/sessions/' + sessionId + '/js-errors', {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body: body
        }).catch(function() {});
      }
    } catch (e) { /* 静默：桥自身绝不报错 */ }
  }

  function describeError(e) {
    var o = { message: '', error_type: null, stack: null, source: null, line: null, col: null };
    try {
      if (typeof e === 'string') { o.message = e; return o; }
      if (e && typeof e === 'object') {
        o.message = String(e.message || e.reason && e.reason.message || e);
        o.error_type = e.name || (e.reason && e.reason.name) || null;
        o.stack = e.stack || (e.reason && e.reason.stack) || null;
      }
    } catch (_) {}
    if (o.stack && o.stack.length > 2000) o.stack = o.stack.substring(0, 2000);
    return o;
  }

  window.addEventListener('error', function(ev) {
    try {
      var o = describeError(ev.error || ev.message);
      o.source = ev.filename || null;
      o.line = ev.lineno != null ? ev.lineno : null;
      o.col = ev.colno != null ? ev.colno : null;
      pushError(o);
    } catch (e) {}
  }, true);

  window.addEventListener('unhandledrejection', function(ev) {
    try {
      pushError(describeError(ev.reason));
    } catch (e) {}
  });

  var origError = console.error;
  console.error = function() {
    try {
      var args = Array.prototype.slice.call(arguments);
      pushError(describeError(args.length === 1 ? args[0] : args.join(' ')));
    } catch (e) {}
    // 用原始引用转发，避免桥内再次调用被包装的 console.error（防自循环）
    origError.apply(console, arguments);
  };

  // unload 时 flush：页面导航/切换/reload 的真实丢失路径
  window.addEventListener('pagehide', flush);
})();
</script>"#;

/// 统一注入三桥：固定顺序 cap（截图）→ err（错误）→ test（测试结果，仅 test/ 页）。
/// session_id 以占位符写入 ERROR_BRIDGE，由 daemon 替换（比浏览器侧正则提取更稳）。
fn inject_bridges(html: &str, session_id: &str, is_test: bool) -> String {
    // cap（截图桥）最先注入
    let mut out = inject_capture_bridge(html);
    // err（错误桥）其次，session_id 占位符替换
    let err_script = ERROR_BRIDGE_SCRIPT.replace("__VISP_SESSION_ID__", session_id);
    out = inject_script_before_head(&out, &err_script);
    // test（测试结果桥）仅 test/ 页，最后注入
    if is_test {
        out = inject_test_bridge(&out);
    }
    out
}

/// 在 `</head>`（否则 `</body>`，再否则末尾）前插入脚本。
fn inject_script_before_head(html: &str, script: &str) -> String {
    let insert_before = |idx: usize| {
        let mut out = String::with_capacity(html.len() + script.len());
        out.push_str(&html[..idx]);
        out.push_str(script);
        out.push_str(&html[idx..]);
        out
    };
    if let Some(idx) = html.find("</head>") {
        insert_before(idx)
    } else if let Some(idx) = html.find("</body>") {
        insert_before(idx)
    } else {
        format!("{html}{script}")
    }
}

/// Inject the capture bridge script into an HTML document.
///
/// The script is inserted before `</head>` when present, otherwise before
/// `</body>`, and appended to the end as a last resort.
fn inject_capture_bridge(html: &str) -> String {
    inject_script_before_head(html, CAPTURE_BRIDGE_SCRIPT)
}

/// JS injected into test pages (test/*.html) to collect test results and
/// POST them back to the daemon after tests complete (or 10s timeout).
const TEST_BRIDGE_SCRIPT: &str = "<script>
(function() {
  var match = location.pathname.match(/\\/sessions\\/([^\\/]+)\\/preview/);
  var sessionId = match ? match[1] : '';
  var reported = false;
  var errors = [];

  window.addEventListener('error', function(e) {
    errors.push(e.message + (e.filename ? ' (' + e.filename + ':' + e.lineno + ')' : ''));
  });

  var origError = console.error;
  console.error = function() {
    errors.push(Array.from(arguments).join(' '));
    origError.apply(console, arguments);
  };

  window.__vispReportTestResults = function(results) {
    if (reported) return;
    reported = true;
    results.errors = errors;
    results.url = location.href;
    fetch('/api/sessions/' + sessionId + '/test/results', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(results)
    }).catch(function() {});
  };

  // 兜底：从常见的结果变量名中读取测试结果（agent 可能用错变量名而非调用上报函数）。
  function readFallbackResults() {
    var candidates = [
      window.__TEST_RESULTS__,
      window.__testResults,
      window.__VISP_TEST_RESULTS__,
      window.__RESULTS__,
      window.TEST_RESULTS
    ];
    for (var i = 0; i < candidates.length; i++) {
      var r = candidates[i];
      if (r && typeof r === 'object' && (typeof r.passed === 'number' || typeof r.failed === 'number')) {
        return {
          passed: typeof r.passed === 'number' ? r.passed : undefined,
          failed: typeof r.failed === 'number' ? r.failed : undefined,
          details: Array.isArray(r.details) ? r.details
            : (Array.isArray(r.errors) ? r.errors : undefined)
        };
      }
    }
    return null;
  }

  setTimeout(function() {
    if (reported) return;
    reported = true;
    var fallback = readFallbackResults();
    var payload = fallback
      ? { timeout: false, errors: errors, body_text: document.body ? document.body.innerText.substring(0, 5000) : '' }
      : { timeout: true, errors: errors, body_text: document.body ? document.body.innerText.substring(0, 5000) : '' };
    if (fallback) {
      if (fallback.passed !== undefined) payload.passed = fallback.passed;
      if (fallback.failed !== undefined) payload.failed = fallback.failed;
      if (fallback.details) payload.details = fallback.details;
    }
    fetch('/api/sessions/' + sessionId + '/test/results', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload)
    }).catch(function() {});
  }, 10000);
})();
</script>";

/// Inject the test bridge script into an HTML document (for test pages only).
fn inject_test_bridge(html: &str) -> String {
    inject_script_before_head(html, TEST_BRIDGE_SCRIPT)
}

/// Simple MIME type mapping based on file extension.
fn mime_type(path: &StdPath) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("wasm") => "application/wasm",
        Some("glb") | Some("gltf") => "model/gltf-binary",
        Some("bin") => "application/octet-stream",
        _ => "application/octet-stream",
    }
}

/// WebSocket endpoint for live file watching.
///
/// GET /api/sessions/:session_id/preview/watch  (WebSocket upgrade)
///
/// Watches the session's project directory recursively. When any file
/// changes (create/modify/delete), sends a JSON message to the client:
/// `{"type":"file_changed","path":"<relative_path>"}`
pub async fn preview_watch(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Response {
    ws.on_upgrade(move |socket| watch_loop(socket, state, session_id))
}

async fn watch_loop(mut socket: WebSocket, state: AppState, session_id: String) {
    // Look up session to get project_path
    let session = match state.session_mgr.get(&session_id) {
        Ok(s) => s,
        Err(e) => {
            let _ = socket
                .send(WsMessage::Text(
                    format!(r#"{{"type":"error","message":"session not found: {e}"}}"#).into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };
    let project_path = session.project_path.clone();
    drop(session);

    // Channel for forwarding notify events to the async loop
    let (tx, mut rx) = mpsc::channel::<notify::Result<notify::Event>>(64);

    // Create the watcher
    let mut watcher = match RecommendedWatcher::new(
        move |res| {
            // This closure runs on the notify worker thread.
            // We use blocking_send to avoid blocking; if the channel is full,
            // we just drop the event.
            let _ = tx.blocking_send(res);
        },
        notify::Config::default(),
    ) {
        Ok(w) => w,
        Err(e) => {
            let _ = socket
                .send(WsMessage::Text(
                    format!(r#"{{"type":"error","message":"watcher init failed: {e}"}}"#).into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };

    // Watch the project directory recursively
    if let Err(e) = watcher.watch(&project_path, RecursiveMode::Recursive) {
        let _ = socket
            .send(WsMessage::Text(
                format!(r#"{{"type":"error","message":"watch failed: {e}"}}"#).into(),
            ))
            .await;
        let _ = socket.close().await;
        return;
    }

    // Debounce: collect events over a short window, then send one reload signal.
    // This prevents rapid-fire reloads when many files change at once.
    let debounce = std::time::Duration::from_millis(300);

    while let Some(res) = rx.recv().await {
        match res {
            Ok(event) => {
                // Only care about content changes (create/modify), not access/metadata-only
                let relevant = matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                );
                if !relevant {
                    continue;
                }

                // Get the relative path of the first changed path
                let rel_path = event
                    .paths
                    .first()
                    .and_then(|p| p.strip_prefix(&project_path).ok())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();

                let msg = format!(r#"{{"type":"file_changed","path":"{rel_path}"}}"#);

                // Send the message; if send fails, client disconnected
                if socket.send(WsMessage::Text(msg.into())).await.is_err() {
                    break;
                }

                // Drain any queued events (debounce)
                let _ = tokio::time::timeout(debounce, rx.recv()).await;
                while rx.try_recv().is_ok() {}
            }
            Err(e) => {
                let _ = socket
                    .send(WsMessage::Text(
                        format!(r#"{{"type":"error","message":"watch error: {e}"}}"#).into(),
                    ))
                    .await;
            }
        }
    }

    let _ = socket.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_markdown_and_txt() {
        assert!(mime_type(StdPath::new("x.md")).contains("text/markdown"));
        assert!(mime_type(StdPath::new("x.markdown")).contains("text/markdown"));
        assert!(mime_type(StdPath::new("x.txt")).contains("text/plain"));
    }

    #[test]
    fn mime_regression() {
        assert!(mime_type(StdPath::new("x.html")).contains("text/html"));
        assert_eq!(mime_type(StdPath::new("x.js")), "text/javascript");
        assert_eq!(mime_type(StdPath::new("x.json")), "application/json");
        assert_eq!(mime_type(StdPath::new("x.png")), "image/png");
    }

    #[test]
    fn capture_bridge_injects_script_marker() {
        let out = inject_capture_bridge("<html><head></head><body>hi</body></html>");
        assert!(out.contains("visp-capture"));
    }

    #[test]
    fn capture_bridge_has_key_apis() {
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("postMessage"));
        assert!(out.contains("toDataURL"));
    }

    #[test]
    fn capture_bridge_selects_largest_canvas() {
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("querySelectorAll('canvas')"));
        assert!(out.contains("b.width * b.height"));
    }

    #[test]
    fn capture_bridge_handles_errors() {
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("catch"));
        assert!(out.contains("error"));
    }

    #[test]
    fn capture_bridge_fallback_renders_full_page_snapshot() {
        // 无 canvas 时：应使用 SVG foreignObject 整页快照（而非旧版纯色假图）
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(
            out.contains("foreignObject"),
            "fallback 应用 SVG foreignObject 渲染整页"
        );
        assert!(
            out.contains("XMLSerializer"),
            "序列化 DOM 需要 XMLSerializer"
        );
        assert!(out.contains("serializeToString(document)"));
        assert!(
            !out.contains("ctx.fillStyle = '#1a1a2e'"),
            "旧版深蓝假图应移除"
        );
    }

    #[test]
    fn capture_bridge_fallback_has_text_snapshot() {
        // SVG 渲染失败时：文本兜底（标题 + innerText），让 vision 至少能看到文字/错误条
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("textSnapshot"));
        assert!(
            out.contains("innerText"),
            "文本兜底应读 body.innerText（含诊断条文字）"
        );
        assert!(out.contains("document.title"));
    }

    #[test]
    fn capture_bridge_fallback_waits_for_dom_ready() {
        // 收到截图请求时若 DOM 未就绪，应等待 readyState complete（最多 3s）再快照
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("readyState"), "应检查 DOM 就绪状态");
        assert!(out.contains("waitReady"));
        assert!(out.contains("3000"), "最多等待 3s");
    }

    #[test]
    fn capture_bridge_fallback_reads_real_background() {
        // 底色取自页面实际背景（getComputedStyle），而非硬编码
        let out = inject_capture_bridge("<html><body>hi</body></html>");
        assert!(out.contains("getComputedStyle(document.body)"));
    }

    #[test]
    fn capture_bridge_preserves_body_content() {
        let html = "<html><body><p>original</p></body></html>";
        let out = inject_capture_bridge(html);
        assert!(out.contains("<p>original</p>"));
    }

    #[test]
    fn test_bridge_injects_report_function() {
        let out = inject_test_bridge("<html><head></head><body>hi</body></html>");
        assert!(out.contains("__vispReportTestResults"));
    }

    #[test]
    fn test_bridge_injects_error_capture() {
        let out = inject_test_bridge("<html><body>hi</body></html>");
        assert!(out.contains("addEventListener('error'"));
        assert!(out.contains("console.error"));
    }

    #[test]
    fn test_bridge_injects_timeout() {
        let out = inject_test_bridge("<html><body>hi</body></html>");
        assert!(out.contains("setTimeout"));
        assert!(out.contains("10000"));
    }

    #[test]
    fn test_bridge_preserves_body_content() {
        let html = "<html><body><p>original</p></body></html>";
        let out = inject_test_bridge(html);
        assert!(out.contains("<p>original</p>"));
    }

    #[test]
    fn test_bridge_has_fallback_result_reader() {
        let out = inject_test_bridge("<html><body>hi</body></html>");
        assert!(out.contains("readFallbackResults"));
        assert!(out.contains("__TEST_RESULTS__"));
        assert!(out.contains("__testResults"));
        assert!(out.contains("__VISP_TEST_RESULTS__"));
        assert!(out.contains("__RESULTS__"));
    }

    #[test]
    fn test_bridge_fallback_reports_real_results_not_timeout() {
        let out = inject_test_bridge("<html><body>hi</body></html>");
        // 兜底分支：读到结果时上报 passed/failed，而非仅 timeout:true
        assert!(out.contains("timeout: false"));
        assert!(out.contains("payload.passed"));
        assert!(out.contains("payload.failed"));
        assert!(out.contains("payload.details"));
    }

    #[test]
    fn error_bridge_injects_into_all_pages() {
        let out = inject_bridges("<html><head></head><body>hi</body></html>", "sess-1", false);
        assert!(out.contains("visp-capture"), "cap 桥应注入");
        assert!(out.contains("js-errors"), "err 桥应注入");
        assert!(out.contains("sess-1"), "session_id 占位符应被替换");
        assert!(!out.contains("__VISP_SESSION_ID__"), "占位符不应残留");
    }

    #[test]
    fn error_bridge_session_id_replaced() {
        let out = inject_bridges("<html><head></head><body>hi</body></html>", "abc123", false);
        assert!(out.contains("var sessionId = 'abc123'"));
        assert!(!out.contains("__VISP_SESSION_ID__"));
    }

    #[test]
    fn inject_bridges_order_cap_then_error_then_test() {
        let out = inject_bridges("<html><head></head><body>hi</body></html>", "sess-1", true);
        let cap = out.find("visp-capture").unwrap();
        let err = out.find("js-errors").unwrap();
        let test = out.find("__vispReportTestResults").unwrap();
        assert!(cap < err, "cap 桥应在 err 桥之前");
        assert!(
            err < test,
            "err 桥应在 test 桥之前（test 仅 is_test 时注入）"
        );
    }

    #[test]
    fn test_bridge_not_injected_for_non_test_page() {
        let out = inject_bridges("<html><head></head><body>hi</body></html>", "sess-1", false);
        assert!(
            !out.contains("__vispReportTestResults"),
            "非测试页不注入 test 桥"
        );
    }

    #[test]
    fn error_bridge_is_defensive() {
        let out = inject_bridges("<html><head></head><body>hi</body></html>", "sess-1", false);
        assert!(out.contains("try/catch") || out.contains("catch(function()"));
        assert!(
            out.contains("sendBeacon"),
            "pagehide 应使用 sendBeacon flush"
        );
        assert!(out.contains("pagehide"));
    }
}
