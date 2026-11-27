use super::*;
use tokio::sync::mpsc;

fn tool_ctx(global_tx: mpsc::Sender<Envelope>) -> ToolContext {
    ToolContext {
        working_dir: std::path::PathBuf::from("/tmp"),
        session_id: Some("sess-1".to_string()),
        permission_rules: None,
        global_tx: Some(global_tx),
        visp_trace_id: None,
        iter_span_w3c_id: None,
    }
}

/// 有 global_tx：发出 CaptureGamePreview envelope（request_id 非空、mpsc 可用），
/// 回传 path 后工具返回成功并携带路径。
#[tokio::test]
async fn test_capture_sends_request_and_returns_path() {
    let (tx, mut rx) = mpsc::channel(8);
    let tool = CaptureGamePreviewTool;
    let ctx = tool_ctx(tx);

    // execute 会阻塞等待回传，spawn 单独 task
    let handle = tokio::spawn(async move { tool.execute(json!({}), &ctx).await });

    let envelope = rx
        .recv()
        .await
        .expect("expected CaptureGamePreview envelope");
    assert_eq!(envelope.session_id, "sess-1");
    let respond = match envelope.message {
        AgentMessage::CaptureGamePreview {
            request_id,
            respond,
        } => {
            assert!(!request_id.is_empty(), "request_id should be generated");
            respond
        }
        _ => panic!("expected AgentMessage::CaptureGamePreview"),
    };

    // mpsc 可用：回传截图路径
    respond
        .send(Ok("/sess/.visp/images/shot.png".to_string()))
        .await
        .expect("mpsc receiver should be alive");

    let result = handle.await.expect("tool task panicked");
    assert!(
        !result.is_error,
        "expected success, got: {}",
        result.content
    );
    assert!(result.content.contains("/sess/.visp/images/shot.png"));
    assert!(
        result
            .content
            .contains("<image: /sess/.visp/images/shot.png>"),
        "success content should carry <image: path> marker for vision agents, got: {}",
        result.content
    );
}

/// 前端回传错误 → 工具返回 error 并携带错误信息。
#[tokio::test]
async fn test_capture_returns_error_when_frontend_fails() {
    let (tx, mut rx) = mpsc::channel(8);
    let tool = CaptureGamePreviewTool;
    let ctx = tool_ctx(tx);

    let handle = tokio::spawn(async move { tool.execute(json!({}), &ctx).await });

    let envelope = rx
        .recv()
        .await
        .expect("expected CaptureGamePreview envelope");
    let respond = match envelope.message {
        AgentMessage::CaptureGamePreview { respond, .. } => respond,
        _ => panic!("expected AgentMessage::CaptureGamePreview"),
    };
    respond
        .send(Err("drawer not open".to_string()))
        .await
        .expect("mpsc receiver should be alive");

    let result = handle.await.expect("tool task panicked");
    assert!(result.is_error, "expected error, got: {}", result.content);
    assert!(result.content.contains("drawer not open"));
}

/// 前端回传空 path → 工具返回 error（不再假装保存成功）。
#[tokio::test]
async fn test_capture_returns_error_on_empty_path() {
    let (tx, mut rx) = mpsc::channel(8);
    let tool = CaptureGamePreviewTool;
    let ctx = tool_ctx(tx);

    let handle = tokio::spawn(async move { tool.execute(json!({}), &ctx).await });

    let envelope = rx
        .recv()
        .await
        .expect("expected CaptureGamePreview envelope");
    let respond = match envelope.message {
        AgentMessage::CaptureGamePreview { respond, .. } => respond,
        _ => panic!("expected AgentMessage::CaptureGamePreview"),
    };
    respond
        .send(Ok(String::new()))
        .await
        .expect("oneshot receiver should be alive");

    let result = handle.await.expect("tool task panicked");
    assert!(result.is_error, "expected error, got: {}", result.content);
    assert!(result.content.contains("未返回有效截图路径"));
}

/// 无 global_tx → error（对齐 OpenGamePreviewTool）。
#[tokio::test]
async fn test_capture_without_global_tx() {
    let tool = CaptureGamePreviewTool;
    let ctx = ToolContext {
        working_dir: std::path::PathBuf::from("/tmp"),
        session_id: Some("sess-1".to_string()),
        permission_rules: None,
        global_tx: None,
        visp_trace_id: None,
        iter_span_w3c_id: None,
    };

    let result = tool.execute(json!({}), &ctx).await;
    assert!(result.is_error);
    assert!(result.content.contains("global_tx"));
}
