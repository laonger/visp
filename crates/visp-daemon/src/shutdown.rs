//! 优雅关停管道（设计 D13）。
//!
//! 三个触发源——Ctrl+C、Shutdown RPC 经 [`Notify`] 的唤醒、SIGTERM——汇入同一
//! 清理路径：停 watcher → 关 MCP → abort gRPC server。
//!
//! hook 侧的**有界 drain** 由可注入的 [`HookDrainHost`] 承接：有 hook 规则时为真实
//! 执行器（`main` 启动接线），零规则时用 [`NoopHookDrain`]（无执行器）。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use visp_daemon::watch::FileWatcher;
use visp_hooks::HookEvent;
use visp_mcp::manager::McpManager;

/// hook drain 的硬上限（设计 D13：≤2s）。
///
/// 宿主与调用方都以此时长为界：宿主应尽力在此内返回，调用方另加同长硬超时
/// 兜底，宿主即使超时也不会拖住关停。
pub const HOOK_DRAIN_BUDGET: Duration = Duration::from_secs(2);

// hook drain 契约迁入库层 `hook_runtime`（执行器在库层实现该契约），在此重导出以
// 保持既有引用（`service.rs`/`main.rs` 的 `crate::shutdown::HookDrainHost`）不变。
pub use visp_daemon::hook_runtime::HookDrainHost;

/// 默认空实现：无 hook 执行器时立即返回，关停行为与旧版一致。
pub struct NoopHookDrain;

#[async_trait]
impl HookDrainHost for NoopHookDrain {
    async fn drain(&self, _budget: Duration) {}

    async fn emit_terminal(&self, _event: HookEvent) {}
}

/// 关停触发源；三者走同一清理路径（设计 D13）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownTrigger {
    /// 终端 Ctrl+C（SIGINT）。
    CtrlC,
    /// Shutdown RPC 经 [`Notify`] 唤醒 daemon main。
    Rpc,
    /// SIGTERM（Unix）。
    Sigterm,
}

/// 等待任一关停触发源。
///
/// 生产路径由 daemon `main` 调用；返回后调用方执行
/// [`run_shutdown_cleanup`]，三入口共用同一清理。
#[cfg(unix)]
pub async fn wait_for_shutdown(notify: &Notify) -> std::io::Result<ShutdownTrigger> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut sigterm = signal(SignalKind::terminate())?;
    Ok(tokio::select! {
        _ = tokio::signal::ctrl_c() => ShutdownTrigger::CtrlC,
        _ = notify.notified() => ShutdownTrigger::Rpc,
        _ = sigterm.recv() => ShutdownTrigger::Sigterm,
    })
}

/// 等待任一关停触发源（非 Unix：无 SIGTERM）。
#[cfg(not(unix))]
pub async fn wait_for_shutdown(notify: &Notify) -> std::io::Result<ShutdownTrigger> {
    Ok(tokio::select! {
        _ = tokio::signal::ctrl_c() => ShutdownTrigger::CtrlC,
        _ = notify.notified() => ShutdownTrigger::Rpc,
    })
}

/// 进程级关停清理（设计 D13）：停 watcher → 关 MCP → abort 服务端任务。
///
/// 三入口（Ctrl+C / Shutdown RPC / SIGTERM）共用，避免重复实现。
/// `mcp.shutdown_all` 幂等（`manager.rs`），与 Shutdown RPC 内的调用双调无副作用。
pub async fn run_shutdown_cleanup(
    watcher: Option<FileWatcher>,
    mcp: Arc<McpManager>,
    server: &JoinHandle<()>,
) {
    // 先停 watcher：关闭路径上不再有 reload 触发（设计 §5.6 生命周期）。
    // stop 为尽力而为（abort 后台任务 + 释放监听），不阻断后续 shutdown。
    if let Some(watcher) = watcher {
        watcher.stop();
    }

    // Gracefully shut down MCP connections before aborting the server.
    mcp.shutdown_all().await;

    server.abort();
}
#[cfg(test)]
#[path = "shutdown_tests.rs"]
mod tests;
