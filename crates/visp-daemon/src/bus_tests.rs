use super::*;
use std::collections::HashSet;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use visp_core::agent::AgentEventFrame;

fn text_frame(text: &str) -> AgentEventFrame {
    AgentEventFrame {
        event: visp_core::agent::AgentEvent::TextDelta(text.to_string()),
        session_id: "sess".to_string(),
        agent_name: "agent".to_string(),
        parent_session_id: None,
        parent_session_name: None,
    }
}

fn text_of(env: &BusEnvelope) -> String {
    match &env.event {
        BusEvent::Frame(frame) => match &frame.event {
            visp_core::agent::AgentEvent::TextDelta(text) => text.clone(),
            _ => panic!("expected TextDelta frame"),
        },
        BusEvent::Hook(_) => panic!("expected Frame event"),
    }
}

/// 将显示域帧包成总线事件。
fn frame_event(frame: AgentEventFrame) -> BusEvent {
    BusEvent::Frame(frame)
}

/// 1. 多订阅者各自收到全量帧，顺序一致。
#[tokio::test]
async fn multiple_subscribers_receive_all_frames_in_order() {
    let bus = EventBus::new();
    let mut a = bus.subscribe();
    let mut b = bus.subscribe();

    const N: usize = 5;
    for i in 0..N {
        bus.publish(frame_event(text_frame(&format!("frame-{i}"))));
    }

    for rx in [&mut a, &mut b] {
        for i in 0..N {
            let env = rx.recv().await.unwrap();
            assert_eq!(text_of(&env), format!("frame-{i}"));
        }
    }
}

/// 2. 订阅前发布的事件会丢（与 mpsc 单消费者语义的显式差异）。
#[tokio::test]
async fn events_published_before_subscribe_are_lost() {
    let bus = EventBus::new();
    bus.publish(frame_event(text_frame("before")));

    let mut rx = bus.subscribe();
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));

    bus.publish(frame_event(text_frame("after")));
    let env = rx.recv().await.unwrap();
    assert_eq!(text_of(&env), "after");
}

/// 3. 无其它订阅者时 publish 不报错（sentinel receiver 兜底）。
#[tokio::test]
async fn publish_without_subscribers_does_not_fail() {
    let bus = EventBus::new();
    assert_eq!(bus.tx.receiver_count(), 1, "sentinel must be held");

    let before = bus.seq();
    bus.publish(frame_event(text_frame("lonely")));
    assert_eq!(bus.seq(), before + 1);
}

/// 4. publish 后订阅者收到，且发布不阻塞。
#[tokio::test]
async fn publish_is_received_without_blocking() {
    let bus = EventBus::new();
    let mut rx = bus.subscribe();

    bus.publish(frame_event(text_frame("hello")));
    let env = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv())
        .await
        .expect("publish should not block receiver")
        .unwrap();
    assert_eq!(text_of(&env), "hello");
}

/// 5. seq 单调严格递增；base ≈ epoch_ms；无重复。
#[tokio::test]
async fn seq_is_monotonic_and_based_on_epoch_ms() {
    let before = epoch_ms();
    let bus = EventBus::new();
    let base = bus.seq();
    let after = epoch_ms();
    assert!(
        before <= base && base <= after,
        "base {base} not within epoch_ms window [{before}, {after}]"
    );

    let mut rx = bus.subscribe();
    const N: u64 = 100;
    for i in 0..N {
        bus.publish(frame_event(text_frame(&format!("f-{i}"))));
    }
    let mut seqs = Vec::new();
    for _ in 0..N {
        seqs.push(rx.recv().await.unwrap().seq);
    }

    for pair in seqs.windows(2) {
        assert!(pair[1] > pair[0], "seq must strictly increase");
    }
    assert_eq!(seqs[0], base, "first seq starts at base");
    let unique: HashSet<u64> = seqs.iter().copied().collect();
    assert_eq!(unique.len() as u64, N, "seq must be unique");
}

/// 6. 容量满 → 订阅者读到 `Lagged(n)`，发布端不阻塞。
#[tokio::test]
async fn overflow_yields_lagged_without_blocking_publisher() {
    let bus = EventBus::new();
    let mut rx = bus.subscribe();

    // 发布超过容量：若发布端会阻塞，本循环无法返回。
    for i in 0..(BUS_CAPACITY + 10) {
        bus.publish(frame_event(text_frame(&format!("f-{i}"))));
    }

    match rx.recv().await {
        Err(RecvError::Lagged(n)) => assert!(n > 0),
        _ => panic!("expected Lagged after exceeding capacity"),
    }
}

/// 7. 经 `EventPublisher` 抽象发布与 inherent publish 落在同一通道（daemon 侧发布契约）。
#[tokio::test]
async fn event_publisher_trait_publishes_to_bus() {
    let bus = EventBus::new();
    let mut rx = bus.subscribe();

    EventPublisher::publish(&bus, frame_event(text_frame("via-trait")));

    let env = rx.recv().await.unwrap();
    assert_eq!(text_of(&env), "via-trait");
}
