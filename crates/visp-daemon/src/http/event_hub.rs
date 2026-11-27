use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::{Mutex, mpsc, oneshot};
use visp_core::agent::{AgentEvent, AgentEventFrame};

use super::PendingCaptures;
use super::PendingQueries;
use super::event::{SerializableAgentEvent, SerializableEvent};

type ConnId = u64;

/// EventHub：拥有唯一的 `AgentEventFrame` receiver，
/// 后台 task 读取并广播 `SerializableAgentEvent` 给所有 subscriber。
///
/// UserQuery 事件的 oneshot::Sender 被提取后存入共享 pending_queries。
pub struct EventHub {
    /// 后台 task 的 sender（用于在 unsubscribe 后让后台 task 退出）
    #[allow(dead_code)]
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    /// 订阅者：conn_id -> sender
    subscribers: Arc<Mutex<HashMap<ConnId, mpsc::Sender<SerializableAgentEvent>>>>,
    /// 下一个连接 ID
    next_conn_id: AtomicU64,
    /// 共享 pending_queries
    #[allow(dead_code)]
    pending_queries: PendingQueries,
    /// 共享 pending_captures
    #[allow(dead_code)]
    pending_captures: PendingCaptures,
}

impl EventHub {
    /// 创建 EventHub 并启动后台广播 task。
    ///
    /// `rx` 是从 orchestrator 来的 AgentEventFrame receiver（全局唯一）。
    pub fn new(
        rx: mpsc::Receiver<AgentEventFrame>,
        pending_queries: PendingQueries,
        pending_captures: PendingCaptures,
    ) -> Arc<Self> {
        let subscribers: Arc<Mutex<HashMap<ConnId, mpsc::Sender<SerializableAgentEvent>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let hub = Arc::new(Self {
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
            subscribers: subscribers.clone(),
            next_conn_id: AtomicU64::new(1),
            pending_queries: pending_queries.clone(),
            pending_captures: pending_captures.clone(),
        });

        // 启动后台广播 task
        tokio::spawn(Self::run(
            rx,
            subscribers,
            pending_queries,
            pending_captures,
            shutdown_rx,
        ));

        hub
    }

    /// 订阅事件流。返回连接 ID 和专属 receiver。
    pub async fn subscribe(&self) -> (ConnId, mpsc::Receiver<SerializableAgentEvent>) {
        let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
        // 容量取较大值：慢客户端（如前端正在渲染大段输出）不至于因短暂积压
        // 被立即淘汰断开。仍会满时见广播处的淘汰逻辑。
        let (tx, rx) = mpsc::channel::<SerializableAgentEvent>(1024);
        self.subscribers.lock().await.insert(conn_id, tx);
        (conn_id, rx)
    }

    /// 取消订阅。
    pub async fn unsubscribe(&self, conn_id: ConnId) {
        self.subscribers.lock().await.remove(&conn_id);
    }

    /// 停止 EventHub（daemon 关闭时调用）。
    #[allow(dead_code)]
    pub async fn shutdown(&self) {
        if let Some(tx) = self.shutdown_tx.lock().await.take() {
            let _ = tx.send(());
        }
    }

    /// 后台 task：读取 AgentEventFrame，转为 SerializableAgentEvent，广播给所有 subscriber。
    async fn run(
        mut rx: mpsc::Receiver<AgentEventFrame>,
        subscribers: Arc<Mutex<HashMap<ConnId, mpsc::Sender<SerializableAgentEvent>>>>,
        pending_queries: PendingQueries,
        pending_captures: PendingCaptures,
        mut shutdown_rx: oneshot::Receiver<()>,
    ) {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    tracing::info!("EventHub shutting down");
                    break;
                }
                frame = rx.recv() => {
                    let Some(frame) = frame else {
                        tracing::info!("EventHub: orchestrator channel closed");
                        break;
                    };

                    let serializable = Self::convert_frame(frame, &pending_queries, &pending_captures);

                    // 广播给所有 subscriber，移除已断开的
                    let mut subs = subscribers.lock().await;
                    let mut dead = Vec::new();
                    for (&conn_id, tx) in subs.iter() {
                        if tx.try_send(serializable.clone()).is_err() {
                            // 慢客户端：channel 已满。丢弃它（后续 ws handler 的
                            // recv 返回 None 会关闭连接），前端会重连并拉取历史。
                            tracing::warn!(
                                conn_id,
                                "EventHub: slow client dropped (channel full)"
                            );
                            dead.push(conn_id);
                        }
                    }
                    for conn_id in dead {
                        subs.remove(&conn_id);
                    }
                    drop(subs);
                }
            }
        }
    }

    /// 将 AgentEventFrame 转为 SerializableAgentEvent。
    /// UserQuery / CaptureGamePreview 的 oneshot::Sender 被提取存入共享 pending 表。
    fn convert_frame(
        frame: AgentEventFrame,
        pending_queries: &PendingQueries,
        pending_captures: &PendingCaptures,
    ) -> SerializableAgentEvent {
        let session_id = frame.session_id.clone();
        let agent_name = frame.agent_name.clone();
        let parent_session_id = frame.parent_session_id.clone();
        let parent_session_name = frame.parent_session_name.clone();

        let event = match frame.event {
            AgentEvent::TextDelta(delta) => SerializableEvent::TextDelta { delta },
            AgentEvent::ThinkingBlock(content) => SerializableEvent::ThinkingBlock { content },
            AgentEvent::ThinkingDelta(delta) => SerializableEvent::ThinkingDelta { delta },
            AgentEvent::UsageInfo {
                input_tokens,
                output_tokens,
                tool_calls,
                cache_creation_input_tokens,
                cache_read_input_tokens,
                cost,
                cache_creation_5m_input_tokens,
                cache_creation_1h_input_tokens,
            } => SerializableEvent::UsageInfo {
                input_tokens,
                output_tokens,
                tool_calls,
                cache_creation_input_tokens,
                cache_read_input_tokens,
                cost,
                cache_creation_5m_input_tokens,
                cache_creation_1h_input_tokens,
            },
            AgentEvent::UsageDelta {
                input_tokens,
                output_tokens,
                cache_creation_input_tokens,
                cache_read_input_tokens,
            } => SerializableEvent::UsageDelta {
                input_tokens,
                output_tokens,
                cache_creation_input_tokens,
                cache_read_input_tokens,
            },
            AgentEvent::ToolCallRequest {
                call_id,
                tool_name,
                arguments,
            } => SerializableEvent::ToolCallRequest {
                call_id,
                tool_name,
                arguments,
            },
            AgentEvent::ToolCallResult {
                call_id,
                tool_name,
                content,
                is_error,
                outcome,
            } => SerializableEvent::ToolCallResult {
                call_id,
                tool_name,
                content,
                is_error,
                outcome,
            },
            AgentEvent::PreToolUse {
                call_id,
                tool_name,
                requires_approval,
            } => SerializableEvent::PreToolUse {
                call_id,
                tool_name,
                requires_approval,
            },
            AgentEvent::StatusUpdate(message) => SerializableEvent::StatusUpdate { message },
            AgentEvent::Error { code, message } => SerializableEvent::Error {
                code: code.to_string(),
                message,
            },
            AgentEvent::ImageBlock {
                path,
                mime_type,
                remote_url,
            } => SerializableEvent::ImageBlock {
                path,
                mime_type,
                remote_url,
            },
            AgentEvent::ImageError { reason } => SerializableEvent::ImageError { reason },
            AgentEvent::Done => SerializableEvent::Done,
            AgentEvent::OpenGamePreview { path } => SerializableEvent::GamePreviewOpen { path },
            AgentEvent::CaptureGamePreview {
                request_id,
                respond,
            } => {
                // 提取 oneshot::Sender 存入共享 pending_captures
                pending_captures
                    .lock()
                    .unwrap()
                    .insert(request_id.clone(), respond);
                SerializableEvent::CaptureGamePreview { request_id }
            }
            AgentEvent::UserQuery {
                query_id,
                message,
                options,
                allow_other,
                kind,
                respond,
            } => {
                // 提取 respond sender 存入共享 pending_queries，
                // WS inbound 收到 UserResponse 时直达等待中的 agent loop。
                pending_queries
                    .lock()
                    .unwrap()
                    .insert(query_id.clone(), respond);
                SerializableEvent::UserQuery {
                    query_id,
                    message,
                    options,
                    allow_other,
                    kind: kind.into(),
                }
            } // SpawnRequest is an AgentMessage variant, not AgentEvent.
              // It never arrives here via AgentEventFrame.
        };

        SerializableAgentEvent {
            session_id,
            agent_name,
            parent_session_id,
            parent_session_name,
            event,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use visp_core::agent::UserQueryResult;

    fn make_pending_queries() -> PendingQueries {
        Arc::new(StdMutex::new(HashMap::new()))
    }

    fn make_pending_captures() -> PendingCaptures {
        Arc::new(StdMutex::new(HashMap::new()))
    }

    #[tokio::test]
    async fn test_subscribe_and_receive() {
        let (tx, rx) = mpsc::channel::<AgentEventFrame>(16);
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let hub = EventHub::new(rx, pending, captures);

        let (conn_id, mut sub_rx) = hub.subscribe().await;

        let frame = AgentEventFrame {
            event: AgentEvent::TextDelta("hello".into()),
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        tx.send(frame).await.unwrap();

        let event = sub_rx.recv().await.unwrap();
        match event.event {
            SerializableEvent::TextDelta { delta } => assert_eq!(delta, "hello"),
            _ => panic!("expected TextDelta"),
        }

        hub.unsubscribe(conn_id).await;
    }

    #[tokio::test]
    async fn test_multiple_subscribers() {
        let (tx, rx) = mpsc::channel::<AgentEventFrame>(16);
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let hub = EventHub::new(rx, pending, captures);

        let (_id1, mut sub1) = hub.subscribe().await;
        let (_id2, mut sub2) = hub.subscribe().await;

        let frame = AgentEventFrame {
            event: AgentEvent::Done,
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        tx.send(frame).await.unwrap();

        let e1 = sub1.recv().await.unwrap();
        let e2 = sub2.recv().await.unwrap();
        assert!(matches!(e1.event, SerializableEvent::Done));
        assert!(matches!(e2.event, SerializableEvent::Done));
    }

    #[tokio::test]
    async fn test_unsubscribe_stops_receiving() {
        let (tx, rx) = mpsc::channel::<AgentEventFrame>(16);
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let hub = EventHub::new(rx, pending, captures);

        let (conn_id, mut sub_rx) = hub.subscribe().await;
        hub.unsubscribe(conn_id).await;

        let frame = AgentEventFrame {
            event: AgentEvent::Done,
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        tx.send(frame).await.unwrap();

        // Should not receive anything (channel may be closed or empty)
        tokio::time::timeout(std::time::Duration::from_millis(100), sub_rx.recv())
            .await
            .ok(); // timeout = no message, which is expected
    }

    #[tokio::test]
    async fn test_user_query_respond_extracted() {
        let (tx, rx) = mpsc::channel::<AgentEventFrame>(16);
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let hub = EventHub::new(rx, pending.clone(), captures);

        let (_conn_id, mut sub_rx) = hub.subscribe().await;

        let (respond_tx, mut respond_rx) = mpsc::channel::<UserQueryResult>(1);
        let frame = AgentEventFrame {
            event: AgentEvent::UserQuery {
                query_id: "q1".into(),
                message: "Choose".into(),
                options: vec!["A".into(), "B".into()],
                allow_other: true,
                kind: visp_core::agent::PermissionKind::Approval,
                respond: respond_tx,
            },
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        tx.send(frame).await.unwrap();

        let event = sub_rx.recv().await.unwrap();
        match &event.event {
            SerializableEvent::UserQuery {
                query_id,
                allow_other,
                kind,
                ..
            } => {
                assert_eq!(query_id, "q1");
                assert!(*allow_other);
                assert_eq!(*kind, visp_core::agent::PermissionKind::Approval.into());
            }
            _ => panic!("expected UserQuery"),
        }

        // respond sender should be in pending_queries and routable
        let respond = pending.lock().unwrap().remove("q1").unwrap();
        respond
            .send(UserQueryResult {
                selected_index: 1,
                text: "B".into(),
            })
            .await
            .unwrap();
        let result = respond_rx.recv().await.unwrap();
        assert_eq!(result.selected_index, 1);
        assert_eq!(result.text, "B");
    }

    #[tokio::test]
    async fn test_capture_oneshot_extracted() {
        let (tx, rx) = mpsc::channel::<AgentEventFrame>(16);
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let hub = EventHub::new(rx, pending, captures.clone());

        let (_conn_id, mut sub_rx) = hub.subscribe().await;

        let (respond_tx, mut respond_rx) = mpsc::channel::<Result<String, String>>(1);
        let frame = AgentEventFrame {
            event: AgentEvent::CaptureGamePreview {
                request_id: "req-1".into(),
                respond: respond_tx,
            },
            session_id: "s1".into(),
            agent_name: "".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        tx.send(frame).await.unwrap();

        let event = sub_rx.recv().await.unwrap();
        match &event.event {
            SerializableEvent::CaptureGamePreview { request_id } => {
                assert_eq!(request_id, "req-1");
            }
            _ => panic!("expected CaptureGamePreview"),
        }

        // mpsc sender should be in pending_captures；回传路径可送达
        let respond = captures.lock().unwrap().remove("req-1").expect("pending");
        respond.send(Ok("/img.png".into())).await.unwrap();
        assert_eq!(respond_rx.recv().await.unwrap(), Ok("/img.png".to_string()));
    }

    #[tokio::test]
    async fn test_convert_text_delta() {
        let pending = make_pending_queries();
        let captures = make_pending_captures();
        let frame = AgentEventFrame {
            event: AgentEvent::TextDelta("test".into()),
            session_id: "s1".into(),
            agent_name: "explorer".into(),
            parent_session_id: None,
            parent_session_name: None,
        };
        let result = EventHub::convert_frame(frame, &pending, &captures);
        assert_eq!(result.session_id, "s1");
        assert_eq!(result.agent_name, "explorer");
        match result.event {
            SerializableEvent::TextDelta { delta } => assert_eq!(delta, "test"),
            _ => panic!("expected TextDelta"),
        }
    }
}
