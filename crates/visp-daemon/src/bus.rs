//! 进程内事件总线（设计 §5 D3）。
//!
//! 基于 `tokio::sync::broadcast`：单源、连接无关、生产者永不阻塞，
//! 订阅者滞后（满 1024）时仅丢最旧并得到 `Lagged(n)`。
//!
//! 显示面通道的唯一来源：orchestrator/reload/watch 发布，每个 Chat 连接
//! `subscribe()` 独立消费（1a-2 已移除旧的 `orchestrator_grpc_tx/rx`）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use visp_core::{BusEvent, EventPublisher};

/// 总线容量（设计 §5 D3：1024 起步）。
const BUS_CAPACITY: usize = 1024;

/// 总线信封：事件载荷 + 发布序号。
#[derive(Clone)]
pub struct BusEnvelope {
    /// 发布序号；`base = epoch_ms`，每次发布 +1。
    pub seq: u64,
    /// 被广播的总线事件（显示域帧或 hook 域事件）。
    pub event: BusEvent,
}

/// 事件总线。
///
/// 常持一个 sentinel `Receiver`，使「无其它订阅者」时 `send` 也不报错。
pub struct EventBus {
    tx: broadcast::Sender<BusEnvelope>,
    /// 单一生序号，初值为启动时刻 epoch 毫秒。
    seq: AtomicU64,
    /// sentinel：常持一个 receiver，保证无外部订阅者时 `send` 不返回错误。
    _sentinel: broadcast::Receiver<BusEnvelope>,
}

impl EventBus {
    /// 创建总线：容量 1024，seq 基数为当前 epoch 毫秒。
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let (tx, sentinel) = broadcast::channel(BUS_CAPACITY);
        Self {
            tx,
            seq: AtomicU64::new(epoch_ms()),
            _sentinel: sentinel,
        }
    }

    /// 发布一帧：发放 seq 后广播。
    ///
    /// **不返回任何错误**：无订阅者、订阅者 lagged 均被忽略，发布端永不阻塞、
    /// 调用方不会因发布结果而 `break`。
    pub fn publish(&self, event: BusEvent) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(BusEnvelope { seq, event });
    }

    /// 订阅总线。只收到订阅之后发布的事件；连接结束即 drop。
    pub fn subscribe(&self) -> broadcast::Receiver<BusEnvelope> {
        self.tx.subscribe()
    }

    /// 当前序号（已发放的最后一个 seq；未发布时即 base）。
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    /// 当前订阅者数量（含常持的 sentinel）；接线测试用于验证「零规则不订阅」。
    #[cfg(test)]
    pub(crate) fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

/// 让 daemon 总线满足 `visp-core` 的发布抽象，供 `Orchestrator` / reload / watch
/// 经统一契约投递 [`BusEvent`]。
impl EventPublisher for EventBus {
    fn publish(&self, event: BusEvent) {
        EventBus::publish(self, event);
    }
}

/// 当前 epoch 毫秒。
fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
#[cfg(test)]
#[path = "bus_tests.rs"]
mod tests;
