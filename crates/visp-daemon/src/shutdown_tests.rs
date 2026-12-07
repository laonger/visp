use super::*;
use std::time::Instant;

/// 等 abort 生效（`abort` 是异步的，任务须被 runtime 轮询后才标记完成）。
async fn wait_aborted(handle: &JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !handle.is_finished() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// 1. Notify 唤醒走 Rpc 触发源。
#[tokio::test]
async fn notify_wakes_shutdown_path() {
    let notify = Arc::new(Notify::new());
    let notify2 = notify.clone();
    let task = tokio::spawn(async move { wait_for_shutdown(&notify2).await });
    notify.notify_one();

    let trigger = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("wait_for_shutdown should wake on notify")
        .unwrap()
        .unwrap();
    assert_eq!(trigger, ShutdownTrigger::Rpc);
}

/// 2. SIGTERM 与 Ctrl+C 汇入同一 `wait_for_shutdown`（同清理路径入口）。
#[cfg(unix)]
#[serial_test::serial]
#[tokio::test]
async fn sigterm_uses_same_shutdown_path() {
    use tokio::signal::unix::{SignalKind, signal};

    // 先安装处理器：既让 wait_for_shutdown 可订阅，也避免信号默认终止测试进程。
    let mut guard = signal(SignalKind::terminate()).unwrap();
    let notify = Notify::new();
    let task = tokio::spawn(async move { wait_for_shutdown(&notify).await });

    // 等待订阅方就绪后触发 SIGTERM。测试进程 handler 已就绪，提前 raise 也安全。
    let deadline = Instant::now() + Duration::from_secs(2);
    while !task.is_finished() && Instant::now() < deadline {
        // SAFETY: `raise` 仅向当前进程发送 SIGTERM，handler 已安装。
        unsafe { libc::raise(libc::SIGTERM) };
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let trigger = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("wait_for_shutdown should wake on SIGTERM")
        .unwrap()
        .unwrap();
    assert_eq!(trigger, ShutdownTrigger::Sigterm);
    assert!(guard.recv().await.is_some(), "SIGTERM 应实际到达进程");
}

/// 3. 关停清理三步：abort server 任务（watcher 为 None、MCP 无会话时幂等）。
#[tokio::test]
async fn cleanup_aborts_server_task() {
    let server = tokio::spawn(async {
        std::future::pending::<()>().await;
    });
    let mcp = Arc::new(McpManager::new(vec![]));

    run_shutdown_cleanup(None, mcp, &server).await;
    wait_aborted(&server).await;

    assert!(server.is_finished(), "server task 应被 abort");
}

/// 4. Notify 唤醒 + 清理三步一体：main 的关停路径可被 Notify 驱动并跑完清理。
#[tokio::test]
async fn notify_drives_cleanup_pipeline() {
    let notify = Arc::new(Notify::new());
    let server = tokio::spawn(async {
        std::future::pending::<()>().await;
    });
    let mcp = Arc::new(McpManager::new(vec![]));
    let notify2 = notify.clone();

    let pipeline = tokio::spawn(async move {
        let trigger = wait_for_shutdown(&notify2).await.unwrap();
        run_shutdown_cleanup(None, mcp, &server).await;
        wait_aborted(&server).await;
        (trigger, server.is_finished())
    });

    notify.notify_one();

    let (trigger, finished) = tokio::time::timeout(Duration::from_secs(2), pipeline)
        .await
        .expect("shutdown pipeline should complete")
        .unwrap();
    assert_eq!(trigger, ShutdownTrigger::Rpc);
    assert!(finished, "清理须 abort server 任务");
}

/// 5. NoopHookDrain 立即返回（无 hook 时关停行为不变）。
#[tokio::test]
async fn noop_drain_returns_immediately() {
    let started = Instant::now();
    time_budget_ok(&NoopHookDrain).await;
    assert!(started.elapsed() < HOOK_DRAIN_BUDGET);
}

async fn time_budget_ok(host: &dyn HookDrainHost) {
    host.drain(HOOK_DRAIN_BUDGET).await;
}
