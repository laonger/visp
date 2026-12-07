use super::*;
use std::collections::HashMap as Map;
use std::time::Instant;

use crate::bus::EventBus;
use visp_config::hooks::{DEFAULT_HOOK_TIMEOUT_MS, HookScope, HooksConfig};
use visp_config::trust::HookTrustStore;
use visp_core::agent::{AgentEvent, AgentEventFrame};
use visp_hooks::{
    HookContext, HookEventName, RecordingHandler, StopPayload, StopStatus, VISP_HOOK_SCHEMA,
};

const PROJECT: &str = "/tmp/visp-project";

fn rule(id: &str) -> HookRule {
    HookRule {
        id: id.to_string(),
        order: None,
        event: vec![HookEventName::Stop],
        matcher: None,
        command: "/bin/true".to_string(),
        args: Vec::new(),
        env: Map::new(),
        cwd: None,
        timeout_ms: DEFAULT_HOOK_TIMEOUT_MS,
        enabled: true,
        on_full: OnFull::DropNew,
        parallel: false,
        cooldown_ms: 0,
        include: Vec::new(),
        scope: HookScope::Global,
    }
}

fn frame(event: AgentEvent) -> AgentEventFrame {
    AgentEventFrame {
        event,
        session_id: "s1".to_string(),
        agent_name: "agent".to_string(),
        parent_session_id: None,
        parent_session_name: None,
    }
}

fn stop_hook_event() -> HookEvent {
    HookEvent {
        context: HookContext {
            schema: VISP_HOOK_SCHEMA,
            hook_event_name: HookEventName::Stop,
            session_id: "s1".to_string(),
            cwd: PROJECT.to_string(),
            source: SessionSource::Startup,
            origin: Origin::Tui,
            seq: None,
        },
        payload: HookPayload::Stop(StopPayload {
            status: StopStatus::Completed,
            input_tokens: 3,
            output_tokens: 5,
            tool_calls: 1,
        }),
    }
}

fn stop_event() -> BusEvent {
    BusEvent::Hook(stop_hook_event())
}

fn tool_frame() -> BusEvent {
    BusEvent::Frame(frame(AgentEvent::ToolCallRequest {
        call_id: "c1".to_string(),
        tool_name: "Bash".to_string(),
        arguments: "{}".to_string(),
    }))
}

fn runtime_with(
    global: &[HookRule],
    project: &[HookRule],
    trusted: bool,
    handler: Arc<RecordingHandler>,
) -> HookRuntime {
    HookRuntime::build_with_handler(global, project, trusted, session_ctx(PROJECT), handler)
}

/// 1. `HookRule` → `DispatchRule` 字段逐一映射。
#[test]
fn dispatch_rule_maps_every_field() {
    let mut rule = rule("r1");
    rule.order = Some(7);
    rule.event = vec![HookEventName::Stop, HookEventName::SessionEnd];
    rule.matcher = Some("^Bash$".to_string());
    rule.enabled = false;
    rule.on_full = OnFull::DropOld;
    rule.parallel = true;
    rule.cooldown_ms = 250;

    let dispatch = dispatch_rule(&rule);
    assert_eq!(dispatch.id, "r1");
    assert_eq!(dispatch.order, Some(7));
    assert_eq!(
        dispatch.event,
        vec![HookEventName::Stop, HookEventName::SessionEnd]
    );
    assert_eq!(dispatch.matcher.as_deref(), Some("^Bash$"));
    assert!(!dispatch.enabled);
    assert_eq!(dispatch.on_full, QueuePolicy::DropOld);
    assert!(dispatch.parallel);
    assert_eq!(dispatch.cooldown_ms, 250);
}

/// 2. `OnFull` ↔ `QueuePolicy` 逐一往返（含缺省 `DropNew`）。
#[test]
fn on_full_round_trips_to_queue_policy() {
    for (on_full, policy) in [
        (OnFull::DropNew, QueuePolicy::DropNew),
        (OnFull::DropOld, QueuePolicy::DropOld),
        (OnFull::CoalesceLatest, QueuePolicy::CoalesceLatest),
    ] {
        assert_eq!(queue_policy(on_full), policy);
        let mut rule = rule("r");
        rule.on_full = on_full;
        assert_eq!(dispatch_rule(&rule).on_full, policy);
    }
}

/// 3. `HookRule` → `ProcessSpec` 字段映射与 `cwd` 解析。
#[test]
fn process_spec_maps_fields_and_resolves_cwd() {
    let mut rule = rule("r");
    rule.command = "/bin/echo".to_string();
    rule.args = vec!["hi".to_string()];
    rule.env = Map::from([
        ("B".to_string(), "2".to_string()),
        ("A".to_string(), "1".to_string()),
    ]);
    rule.cwd = Some("project".to_string());
    rule.timeout_ms = 1234;

    let spec = process_spec(&rule, PROJECT);
    assert_eq!(spec.command, "/bin/echo");
    assert_eq!(spec.args, vec!["hi".to_string()]);
    assert_eq!(
        spec.env,
        vec![
            ("A".to_string(), "1".to_string()),
            ("B".to_string(), "2".to_string())
        ]
    );
    assert_eq!(spec.cwd, Some(PathBuf::from(PROJECT)));
    assert_eq!(spec.timeout_ms, 1234);

    // 缺省 cwd → None（执行器回退 project_path）。
    rule.cwd = None;
    assert_eq!(process_spec(&rule, PROJECT).cwd, None);

    // 显式路径原样透传。
    rule.cwd = Some("/elsewhere".to_string());
    assert_eq!(
        process_spec(&rule, PROJECT).cwd,
        Some(PathBuf::from("/elsewhere"))
    );
}

/// 4a. 项目规则未受信任 → 不进入执行集（只有全局规则被执行）。
#[tokio::test]
async fn untrusted_project_rules_are_excluded() {
    let handler = Arc::new(RecordingHandler::new());
    let global = vec![rule("global")];
    let project = vec![rule("project-rule")];
    let runtime = runtime_with(&global, &project, false, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("全局规则应被执行");

    let records = handler.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].rule_id, "global");
}

/// 4b. 项目规则受信任 → 与全局规则一并进入执行集。
#[tokio::test]
async fn trusted_project_rules_are_included() {
    let handler = Arc::new(RecordingHandler::new());
    let global = vec![rule("global")];
    let project = vec![rule("project-rule")];
    let runtime = runtime_with(&global, &project, true, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(2))
        .await
        .expect("全局与项目规则均应被执行");

    let ids: Vec<String> = handler
        .records()
        .into_iter()
        .map(|record| record.rule_id)
        .collect();
    assert_eq!(ids, vec!["global".to_string(), "project-rule".to_string()]);
}

/// 4c. `project_rules_trusted` 走 `trust::verify`：未信任 false、信任后 true。
#[test]
fn project_rules_trusted_follows_verify() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    std::fs::create_dir_all(project.join(".visp/hooks")).unwrap();
    std::fs::write(project.join(".visp/hooks/a.sh"), "#!/bin/sh\n").unwrap();

    let mut rule = rule("p");
    rule.scope = HookScope::Project;
    rule.command = ".visp/hooks/a.sh".to_string();
    let rules = vec![rule];

    let mut store = HookTrustStore::default();
    assert!(!project_rules_trusted(project, &rules, &store));
    store.trust(project, &rules).unwrap();
    assert!(project_rules_trusted(project, &rules, &store));
}

/// 5. `Hook` 事件 → Handler 被调用一次，事件/信号与 seq 回填正确。
#[tokio::test]
async fn hook_event_dispatches_once_with_payload_and_seq() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule("r")], &[], false, handler.clone());

    runtime.dispatch_event(stop_event(), 42);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("handler 应被调用一次");

    let records = handler.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].rule_id, "r");
    assert_eq!(records[0].event.event, HookEventName::Stop);
    assert_eq!(records[0].event.source.as_deref(), Some("startup"));

    let payload: serde_json::Value =
        serde_json::from_str(records[0].event.payload.as_deref().unwrap()).unwrap();
    assert_eq!(payload["hook_event_name"], "Stop");
    assert_eq!(payload["seq"], 42);
}

/// 6. `Frame` 事件经 `hook_map` 映射后派发（tool_name 参与 matcher）。
#[tokio::test]
async fn mapped_frame_dispatches_tool_event() {
    let mut rule = rule("r");
    rule.event = vec![HookEventName::ToolCallRequested];
    rule.matcher = Some("^Bash$".to_string());
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule], &[], false, handler.clone());

    runtime.dispatch_event(tool_frame(), 3);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("映射后的事件应被派发");

    let records = handler.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].event.event, HookEventName::ToolCallRequested);
    assert_eq!(records[0].event.tool_name.as_deref(), Some("Bash"));
}

/// 7. `Frame` 映射为 `None` → 不调用（规则命中全部事件仍不触发）。
#[tokio::test]
async fn unmapped_frame_is_ignored() {
    let mut rule = rule("r");
    rule.event = HookEventName::ALL.to_vec();
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule], &[], false, handler.clone());

    runtime.dispatch_event(
        BusEvent::Frame(frame(AgentEvent::TextDelta("hi".to_string()))),
        1,
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(handler.records().is_empty());
}

/// 8. 零规则 → 无派发（返回空运行时，不返回 None）。
#[tokio::test]
async fn zero_rules_dispatch_nothing() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[], &[], false, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    runtime.dispatch_event(tool_frame(), 2);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(handler.records().is_empty());
}

/// 9a. 忙碌时 `drain` 在 budget 内返回（有界，不悬挂），并停止接收新派发。
#[tokio::test]
async fn drain_is_bounded_when_busy() {
    let handler = Arc::new(RecordingHandler::blocking());
    let runtime = runtime_with(&[rule("r")], &[], false, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("worker 应已进入执行");

    let budget = Duration::from_millis(80);
    let started = Instant::now();
    let drained = runtime.drain(budget).await;
    let elapsed = started.elapsed();

    assert!(!drained, "阻塞执行时不应判为排空");
    assert!(elapsed >= budget, "应在 budget 用尽后返回");
    assert!(
        elapsed < budget + Duration::from_secs(1),
        "应尽快返回，不悬挂"
    );

    runtime.dispatch_event(stop_event(), 2);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(handler.records().len(), 1, "drain 后不应再派发");

    handler.release();
}

/// 9b. 空闲时 `drain` 立即判为排空。
#[tokio::test]
async fn drain_returns_true_when_idle() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule("r")], &[], false, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("worker 应已执行");
    tokio::time::sleep(Duration::from_millis(20)).await;

    assert!(runtime.drain(Duration::from_millis(500)).await);
}

/// 9c. `HookDrainHost` 可经 `Arc<dyn>` 注入（关停管道契约）。
#[tokio::test]
async fn drain_host_trait_object_works() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[], &[], false, handler);
    let host: Arc<dyn HookDrainHost> = Arc::new(runtime);
    host.drain(Duration::from_millis(10)).await;
}

/// 9d. 回归（SessionEnd 竞态修复）：`emit_terminal` 绕过 `accepting` 门控——
///     `drain`（accepting=false）之后仍能把事件入队并被 handler 观察到；
///     对照 `dispatch_event` 此时被丢弃。
#[tokio::test]
async fn emit_terminal_delivers_after_drain() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = Arc::new(runtime_with(&[rule("r")], &[], false, handler.clone()));
    let host: Arc<dyn HookDrainHost> = runtime.clone();

    // 先 drain → accepting=false。
    host.drain(Duration::from_millis(200)).await;

    // drain 之后经总线派发 → 丢弃，不触发 handler。
    runtime.dispatch_event(stop_event(), 1);
    assert_eq!(runtime.hook_stats().dropped, 1);
    assert!(handler.records().is_empty());

    // drain 之后直投终态 → 不被丢弃，handler 观察到。
    host.emit_terminal(stop_hook_event()).await;
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("emit_terminal 应在 drain 之后仍被派发");
    assert_eq!(handler.records()[0].rule_id, "r");
    assert_eq!(runtime.hook_stats().emitted, 1);
    assert_eq!(runtime.hook_stats().dropped, 1, "直投不计入丢弃");
}

/// 9e. 回归（关停顺序）：先 `emit_terminal` 再 `drain`，终态事件不会丢失
///     （与 daemon `shutdown` 的顺序一致）。
#[tokio::test]
async fn emit_terminal_then_drain_keeps_event() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = Arc::new(runtime_with(&[rule("r")], &[], false, handler.clone()));
    let host: Arc<dyn HookDrainHost> = runtime.clone();

    host.emit_terminal(stop_hook_event()).await;
    host.drain(Duration::from_millis(500)).await;

    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("先 emit_terminal 再 drain，终态事件不应丢失");
    assert_eq!(handler.records()[0].rule_id, "r");
}

// ── 计数与只读快照（步骤 1b-3a：设计 §15） ──

/// 可注入的执行计数来源（测试用）。
#[derive(Default)]
struct FakeExecCounters {
    executed: AtomicU64,
    failed: AtomicU64,
    timed_out: AtomicU64,
}

impl ExecCounters for FakeExecCounters {
    fn executed(&self) -> u64 {
        self.executed.load(Ordering::SeqCst)
    }
    fn failed(&self) -> u64 {
        self.failed.load(Ordering::SeqCst)
    }
    fn timed_out(&self) -> u64 {
        self.timed_out.load(Ordering::SeqCst)
    }
}

/// 轮询等待条件成立（有上限，避免悬挂）。
async fn wait_until(mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !cond() {
        assert!(Instant::now() < deadline, "条件未在超时内满足");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 11a. 快照初值为零，且携带生效规则摘要（id/scope/enabled）。
#[test]
fn stats_snapshot_lists_effective_rules() {
    let mut project_rule = rule("project");
    project_rule.scope = HookScope::Project;
    project_rule.enabled = false;
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule("global")], &[project_rule], true, handler);

    let snapshot = runtime.hook_stats();
    assert_eq!(
        (
            snapshot.emitted,
            snapshot.dropped,
            snapshot.executed,
            snapshot.failed,
            snapshot.timed_out,
        ),
        (0, 0, 0, 0, 0)
    );
    assert_eq!(snapshot.rules.len(), 2);
    assert_eq!(snapshot.rules[0].id, "global");
    assert_eq!(snapshot.rules[0].scope_str(), "global");
    assert!(snapshot.rules[0].enabled);
    assert_eq!(snapshot.rules[1].id, "project");
    assert_eq!(snapshot.rules[1].scope_str(), "project");
    assert!(!snapshot.rules[1].enabled);
}

/// 11b. `emitted` 随进入运行时的 hook 事件增长；未映射帧不计。
#[tokio::test]
async fn stats_emitted_grows_with_dispatched_events() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule("r")], &[], false, handler);
    assert_eq!(runtime.hook_stats().emitted, 0);

    runtime.dispatch_event(stop_event(), 1);
    // 未映射帧（规则命中全部事件也不派发）不计入 emitted。
    runtime.dispatch_event(BusEvent::Frame(frame(AgentEvent::TextDelta("x".into()))), 2);

    assert_eq!(runtime.hook_stats().emitted, 1);
    assert_eq!(runtime.hook_stats().dropped, 0);
}

/// 11c. `dropped` 记录关停（drain）后到达的派发与总线滞后丢弃。
#[tokio::test]
async fn stats_dropped_records_post_drain_and_lag() {
    let handler = Arc::new(RecordingHandler::new());
    let runtime = runtime_with(&[rule("r")], &[], false, handler.clone());

    runtime.dispatch_event(stop_event(), 1);
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("首条事件应被派发");
    assert!(runtime.drain(Duration::from_millis(200)).await);

    // drain 之后再派发 → 计为 dropped，不增加 emitted。
    runtime.dispatch_event(stop_event(), 2);
    assert_eq!(runtime.hook_stats().emitted, 1);
    assert_eq!(runtime.hook_stats().dropped, 1);

    // 总线滞后（broadcast Lagged）跳过的条数计入 dropped。
    runtime.record_dropped(3);
    assert_eq!(runtime.hook_stats().dropped, 4);
}

/// 11d. `executed`/`failed`/`timed_out` 从注入的执行计数来源读取。
#[tokio::test]
async fn stats_reads_injected_exec_counters() {
    let handler = Arc::new(RecordingHandler::new());
    let counters = Arc::new(FakeExecCounters::default());
    let runtime = HookRuntime::build_with_handler_and_counters(
        &[rule("r")],
        &[],
        false,
        session_ctx(PROJECT),
        handler,
        counters.clone(),
    );

    counters.executed.fetch_add(2, Ordering::SeqCst);
    counters.failed.fetch_add(1, Ordering::SeqCst);
    counters.timed_out.fetch_add(4, Ordering::SeqCst);

    let snapshot = runtime.hook_stats();
    assert_eq!(
        (snapshot.executed, snapshot.failed, snapshot.timed_out),
        (2, 1, 4)
    );
}

/// 11e. 默认 `SpawnHandler` 路径：真实进程的执行结果反映到快照。
#[tokio::test]
async fn stats_counts_real_spawn_handler_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();

    let mut ok_rule = rule("ok");
    ok_rule.command = "sh".to_string();
    ok_rule.args = vec!["-c".to_string(), "exit 0".to_string()];
    let mut fail_rule = rule("fail");
    fail_rule.command = "sh".to_string();
    fail_rule.args = vec!["-c".to_string(), "exit 3".to_string()];
    let mut timeout_rule = rule("timeout");
    timeout_rule.command = "sh".to_string();
    timeout_rule.args = vec!["-c".to_string(), "sleep 5".to_string()];
    timeout_rule.timeout_ms = 50;

    let runtime = HookRuntime::build(
        &[ok_rule, fail_rule, timeout_rule],
        &[],
        false,
        session_ctx(project),
    );

    runtime.dispatch_event(stop_event(), 1);
    wait_until(|| {
        let stats = runtime.hook_stats();
        stats.executed == 1 && stats.failed == 1 && stats.timed_out == 1
    })
    .await;

    let snapshot = runtime.hook_stats();
    assert_eq!(snapshot.executed, 1);
    assert_eq!(snapshot.failed, 1);
    assert_eq!(snapshot.timed_out, 1);
}

/// 11f. `NoopHookStats` 返回全零 + 空规则（无执行器时的只读兜底）。
#[test]
fn noop_hook_stats_is_all_zero() {
    assert_eq!(NoopHookStats.hook_stats(), HookStatsSnapshot::default());
}

// ── 接线 helper（bus → dispatch；任务 1b-2c-b） ──

/// 10a. 零规则 → 不构建、不订阅（零开销）。
#[tokio::test]
async fn setup_without_rules_returns_none_and_does_not_subscribe() {
    let bus = Arc::new(EventBus::new());
    let before = bus.receiver_count();

    assert!(
        setup_hook_runtime(
            &HooksConfig::default(),
            Path::new(PROJECT),
            &HookTrustStore::default(),
            &bus,
        )
        .is_none()
    );
    assert_eq!(bus.receiver_count(), before, "零规则不应订阅总线");
}

/// 10b. 有全局规则 → `Some`；总线发布可映射 `Frame` 后 handler 被调用；
///      返回的运行时可用作 `Arc<dyn HookDrainHost>`。
#[tokio::test]
async fn setup_with_global_rule_wires_bus_frame_to_handler() {
    let bus = Arc::new(EventBus::new());
    let handler = Arc::new(RecordingHandler::new());
    let mut rule = rule("global");
    rule.event = vec![HookEventName::ToolCallRequested];
    rule.matcher = Some("^Bash$".to_string());
    let config = HooksConfig { rules: vec![rule] };

    let runtime = setup_hook_runtime_with_handler(
        &config,
        Path::new(PROJECT),
        &HookTrustStore::default(),
        &bus,
        handler.clone(),
    )
    .expect("有规则应构建运行时");

    bus.publish(tool_frame());
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("Frame 应经总线映射后被派发");
    let records = handler.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].rule_id, "global");

    let host: Arc<dyn HookDrainHost> = runtime;
    host.drain(Duration::from_millis(10)).await;
}

/// 10c. 未注入 handler 时走默认 `SpawnHandler` 构建路径。
#[tokio::test]
async fn setup_with_default_handler_returns_runtime() {
    let bus = Arc::new(EventBus::new());
    let mut rule = rule("global");
    rule.command = "/bin/true".to_string();
    let config = HooksConfig { rules: vec![rule] };

    let runtime = setup_hook_runtime(
        &config,
        Path::new(PROJECT),
        &HookTrustStore::default(),
        &bus,
    )
    .expect("有全局规则应构建运行时");

    let host: Arc<dyn HookDrainHost> = runtime;
    host.drain(Duration::from_millis(10)).await;
}

/// 10d. 项目级规则未受信任 → 被排除（不派发）；全局规则不受影响。
#[tokio::test]
async fn setup_excludes_untrusted_project_rules() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    std::fs::create_dir_all(project.join(".visp/hooks")).unwrap();
    std::fs::write(project.join(".visp/hooks/a.sh"), "#!/bin/sh\n").unwrap();

    let mut project_rule = rule("project-rule");
    project_rule.scope = HookScope::Project;
    project_rule.command = ".visp/hooks/a.sh".to_string();
    project_rule.event = vec![HookEventName::ToolCallRequested];

    let mut global_rule = rule("global");
    global_rule.event = vec![HookEventName::ToolCallRequested];

    let config = HooksConfig {
        rules: vec![global_rule, project_rule],
    };
    let bus = Arc::new(EventBus::new());
    let handler = Arc::new(RecordingHandler::new());
    setup_hook_runtime_with_handler(
        &config,
        project,
        &HookTrustStore::default(),
        &bus,
        handler.clone(),
    )
    .expect("有全局规则应构建运行时");

    bus.publish(tool_frame());
    tokio::time::timeout(Duration::from_secs(1), handler.wait_for(1))
        .await
        .expect("全局规则应被派发");
    tokio::time::sleep(Duration::from_millis(50)).await;

    let ids: Vec<String> = handler
        .records()
        .into_iter()
        .map(|record| record.rule_id)
        .collect();
    assert_eq!(
        ids,
        vec!["global".to_string()],
        "未受信任的项目规则不得派发"
    );
}

/// 10e. 仅有未受信任的项目规则 → 生效规则为零 → 返回 `None`（不订阅）。
#[tokio::test]
async fn setup_with_only_untrusted_project_rules_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    std::fs::create_dir_all(project.join(".visp/hooks")).unwrap();
    std::fs::write(project.join(".visp/hooks/a.sh"), "#!/bin/sh\n").unwrap();

    let mut project_rule = rule("project-rule");
    project_rule.scope = HookScope::Project;
    project_rule.command = ".visp/hooks/a.sh".to_string();
    let config = HooksConfig {
        rules: vec![project_rule],
    };
    let bus = Arc::new(EventBus::new());
    let before = bus.receiver_count();

    assert!(setup_hook_runtime(&config, project, &HookTrustStore::default(), &bus).is_none());
    assert_eq!(bus.receiver_count(), before, "未信任项目规则不应订阅总线");
}
