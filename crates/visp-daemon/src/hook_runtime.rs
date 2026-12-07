//! hook 运行时：规则适配 + 信任门控 + 分发 + 有界 drain
//! （设计 §5 D4 执行语义 / §7.2–§7.3 规则与作用域 / §5 D13 关停 drain）。
//!
//! 本模块把配置层（[`HookRule`]）与执行内核（[`visp_hooks::Executor`]）接线起来：
//!
//! - **规则适配**：`HookRule` → [`DispatchRule`]（匹配/排序/队列）与 `HookRule` → [`ProcessSpec`]
//!   （进程执行规格）；`cwd` 中的字面量 `project` 解析为会话/项目路径。
//! - **信任门控**（设计 §7.3 / §8.2）：全局规则全部进入执行集；项目规则**仅**在
//!   [`verify`] `== Trusted` 时进入，未信任则整体跳过。
//! - **分发**：`BusEvent::Hook` 直接转 [`DispatchInput`]；`BusEvent::Frame` 经
//!   [`crate::hook_map`] 映射，未映射的帧忽略。总线 `seq` 回填到事件信封。
//! - **关停 drain**（设计 D13）：实现 [`HookDrainHost`]，在 budget 内停止接收新工作并
//!   尽力排空执行队列。
//!
//! [`HookDrainHost`] 原定义于 daemon 的优雅关停管道；为让执行器在**库层**即可实现该
//! 契约（bin 无法被库反向依赖），契约定义迁入本模块，并由 `shutdown` 重新导出以保持
//! 既有引用（`service.rs`/`main.rs`）不变。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::broadcast;

use visp_config::hooks::{HookRule, HookScope, HooksConfig, OnFull};
use visp_config::trust::{HookTrustStore, TrustStatus, verify};
use visp_core::bus::BusEvent;
use visp_hooks::{
    DispatchInput, DispatchRule, Executor, Handler, HookEvent, HookPayload, Origin, PermissionKind,
    ProcessSpec, QueuePolicy, SessionSource, SpawnHandler,
};

use crate::bus::EventBus;
use crate::hook_map::{MapCtx, map_frame};

/// 关停期的 hook drain 宿主（设计 D13）。
///
/// 契约：`drain` 必须在 `budget` 内返回；真实执行器停止接收新 hook 工作、等待在飞
/// 执行完成后返回。调用方另有同长硬超时兜底，宿主即使超时也不会拖住关停。
#[async_trait]
#[allow(clippy::double_must_use)] // async_trait 展开的 Pin<Box<dyn Future>> 触发误报
pub trait HookDrainHost: Send + Sync {
    /// 在 `budget` 内排空在飞的 hook 执行。
    async fn drain(&self, budget: Duration);

    /// 关停期**同步直投**终态事件（如 `SessionEnd`）。
    ///
    /// 与总线投递不同，本方法不经消费者任务、不受 `accepting` 门控限制：即使已在
    /// [`HookDrainHost::drain`] 之后调用，终态事件仍会入队执行，杜绝「终态 hook 因
    /// 总线/关停竞态被丢弃」。
    async fn emit_terminal(&self, event: HookEvent);
}

/// 生效规则摘要：`id` / 作用域 / 启用状态（设计 §15 `GetHookStats` 规则列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSummary {
    /// 规则唯一名。
    pub id: String,
    /// 规则来源作用域。
    pub scope: HookScope,
    /// 是否启用。
    pub enabled: bool,
}

impl RuleSummary {
    /// 作用域的 proto 拼写（与 `HookScope` serde `lowercase` 一致）。
    pub fn scope_str(&self) -> &'static str {
        match self.scope {
            HookScope::Global => "global",
            HookScope::Project => "project",
        }
    }
}

/// hook 运行时只读计数 + 生效规则摘要（设计 §15：五类计数）。
///
/// `emitted`/`dropped` 由 [`HookRuntime`] 计数；`executed`/`failed`/`timed_out`
/// 取自执行器（默认 [`SpawnHandler`] 的 `HookStats`）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HookStatsSnapshot {
    /// 进入运行时的 hook 事件数。
    pub emitted: u64,
    /// 运行时丢弃的事件数（关停后到达 / 总线消费者滞后）。
    pub dropped: u64,
    /// 进程正常退出（exit code 0）次数。
    pub executed: u64,
    /// 启动后失败次数（非零退出 / 被信号终止 / 等待出错）。
    pub failed: u64,
    /// 超时被杀次数。
    pub timed_out: u64,
    /// 生效规则摘要（按执行集顺序：全局在前）。
    pub rules: Vec<RuleSummary>,
}

/// 进程执行计数来源（设计 §15：`executed`/`failed`/`timed_out`）。
///
/// 默认执行器 [`SpawnHandler`] 自带 `HookStats`；注入自定义 [`Handler`] 时缺省为
/// [`NoopExecCounters`]（恒零），测试可注入其它实现。
pub trait ExecCounters: Send + Sync {
    /// 正常退出次数。
    fn executed(&self) -> u64;
    /// 失败次数。
    fn failed(&self) -> u64;
    /// 超时次数。
    fn timed_out(&self) -> u64;
}

impl ExecCounters for SpawnHandler {
    fn executed(&self) -> u64 {
        self.stats().executed()
    }
    fn failed(&self) -> u64 {
        self.stats().failed()
    }
    fn timed_out(&self) -> u64 {
        self.stats().timed_out()
    }
}

/// 恒零执行计数（注入 handler 无进程计数时的兜底）。
#[derive(Debug, Default)]
pub struct NoopExecCounters;

impl ExecCounters for NoopExecCounters {
    fn executed(&self) -> u64 {
        0
    }
    fn failed(&self) -> u64 {
        0
    }
    fn timed_out(&self) -> u64 {
        0
    }
}

/// 只读 hook 统计来源（`GetHookStats` RPC 的数据面）。
///
/// 实现必须**只读**且线程安全：读取不得触发派发/执行等副作用。
pub trait HookStatsSource: Send + Sync {
    /// 读取当前计数与生效规则摘要。
    fn hook_stats(&self) -> HookStatsSnapshot;
}

/// 无 hook 运行时的只读统计实现（全零计数 + 空规则表）。
#[derive(Debug, Default)]
pub struct NoopHookStats;

impl HookStatsSource for NoopHookStats {
    fn hook_stats(&self) -> HookStatsSnapshot {
        HookStatsSnapshot::default()
    }
}

/// 以会话/项目路径构造默认映射上下文（`cwd=project_path`、`source=Startup`、`origin=Tui`）。
pub fn session_ctx(project_path: impl Into<String>) -> MapCtx {
    let project_path = project_path.into();
    MapCtx {
        cwd: project_path.clone(),
        source: SessionSource::Startup,
        origin: Origin::Tui,
        project_path,
    }
}

/// 规则队列溢出策略适配：`OnFull` → [`QueuePolicy`]（同义枚举，crate 边界单向映射）。
pub fn queue_policy(on_full: OnFull) -> QueuePolicy {
    match on_full {
        OnFull::DropNew => QueuePolicy::DropNew,
        OnFull::DropOld => QueuePolicy::DropOld,
        OnFull::CoalesceLatest => QueuePolicy::CoalesceLatest,
    }
}

/// 规则适配：`HookRule` → [`DispatchRule`]（仅匹配/排序/队列字段）。
pub fn dispatch_rule(rule: &HookRule) -> DispatchRule {
    DispatchRule {
        id: rule.id.clone(),
        order: rule.order,
        event: rule.event.clone(),
        matcher: rule.matcher.clone(),
        enabled: rule.enabled,
        on_full: queue_policy(rule.on_full),
        parallel: rule.parallel,
        cooldown_ms: rule.cooldown_ms,
    }
}

/// 规则适配：`HookRule` → [`ProcessSpec`]（进程执行规格）。
///
/// `env` 按 key 排序以确定性；`cwd` 的字面量 `project` 解析为 `project_path`，
/// 缺省保留 `None`（由 [`SpawnHandler`] 取 `project_path`）。
pub fn process_spec(rule: &HookRule, project_path: &str) -> ProcessSpec {
    let mut env: Vec<(String, String)> = rule
        .env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    env.sort();
    ProcessSpec {
        command: rule.command.clone(),
        args: rule.args.clone(),
        env,
        timeout_ms: rule.timeout_ms,
        cwd: resolve_cwd(rule.cwd.as_deref(), project_path),
    }
}

/// 解析规则 `cwd`：字面量 `project` → 会话/项目路径；其余原样。
fn resolve_cwd(cwd: Option<&str>, project_path: &str) -> Option<PathBuf> {
    match cwd {
        None => None,
        Some("project") => Some(PathBuf::from(project_path)),
        Some(path) => Some(PathBuf::from(path)),
    }
}

/// 便捷入口：以信任存储判定项目级规则是否可运行（`trust::verify(...) == Trusted`）。
///
/// 无项目级规则时 [`verify`] 返回 `NotRequired`，此处返回 `false`（无需门控，交由
/// 调用方按「无项目规则」处理）。
pub fn project_rules_trusted(project: &Path, rules: &[HookRule], store: &HookTrustStore) -> bool {
    matches!(verify(project, rules, store), TrustStatus::Trusted)
}

/// 未受信任的项目规则被排除时的统一告警。
fn warn_untrusted_project_rules(project_rules: &[HookRule]) {
    tracing::warn!(
        count = project_rules.len(),
        "项目 hook 规则未受信任，本次不加载"
    );
}

/// 接线 hook 运行时到事件总线（进程装配入口）。
///
/// 规则取自合并后的 [`HooksConfig`]：按 [`HookScope`] 拆分全局/项目规则，项目规则经
/// [`project_rules_trusted`] 门控。**生效规则为空**（无规则，或仅有未受信任的项目规则）
/// 时返回 `None`——不构建执行器、不订阅总线、零开销。有生效规则时以默认
/// [`SpawnHandler`] 构建运行时、订阅总线并 spawn 消费循环：`BusEnvelope.event` 与 `seq`
/// 逐条交给 [`HookRuntime::dispatch_event`]（`Lagged` 记 warn 后继续，`Closed` 退出）。
///
/// 返回的运行时兼作关停期 [`HookDrainHost`]。
pub fn setup_hook_runtime(
    config: &HooksConfig,
    project_path: &Path,
    trust_store: &HookTrustStore,
    bus: &Arc<EventBus>,
) -> Option<Arc<HookRuntime>> {
    setup_hook_runtime_inner(config, project_path, trust_store, bus, None)
}

/// 可注入 [`Handler`] 的接线入口（测试 / 内嵌消费者用）。
///
/// 与 [`setup_hook_runtime`] 行为一致，仅以 `handler` 替代默认 [`SpawnHandler`]。
pub fn setup_hook_runtime_with_handler(
    config: &HooksConfig,
    project_path: &Path,
    trust_store: &HookTrustStore,
    bus: &Arc<EventBus>,
    handler: Arc<dyn Handler>,
) -> Option<Arc<HookRuntime>> {
    setup_hook_runtime_inner(config, project_path, trust_store, bus, Some(handler))
}

/// 拆分合并后的规则集为（全局, 项目）两份，保持原顺序。
fn split_scopes(config: &HooksConfig) -> (Vec<HookRule>, Vec<HookRule>) {
    let global = config
        .rules
        .iter()
        .filter(|rule| rule.scope == HookScope::Global)
        .cloned()
        .collect();
    let project = config
        .rules
        .iter()
        .filter(|rule| rule.scope == HookScope::Project)
        .cloned()
        .collect();
    (global, project)
}

/// 订阅总线并 spawn 消费循环（`Lagged` 记 warn 后继续，`Closed` 退出）。
fn subscribe_bus(runtime: Arc<HookRuntime>, bus: &Arc<EventBus>) {
    let mut receiver = bus.subscribe();
    let consumer = Arc::clone(&runtime);
    tokio::spawn(async move {
        loop {
            match receiver.recv().await {
                Ok(envelope) => consumer.dispatch_event(envelope.event, envelope.seq),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    consumer.record_dropped(skipped);
                    tracing::warn!(skipped, "hook 运行时消费滞后，丢弃部分事件");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// 接线主体：规则拆分 + 信任门控 + 零开销短路 + 构建 + 订阅 + 消费循环。
fn setup_hook_runtime_inner(
    config: &HooksConfig,
    project_path: &Path,
    trust_store: &HookTrustStore,
    bus: &Arc<EventBus>,
    handler: Option<Arc<dyn Handler>>,
) -> Option<Arc<HookRuntime>> {
    let (global, project) = split_scopes(config);
    let trusted = project_rules_trusted(project_path, &project, trust_store);

    // 生效规则为零 → 不构建、不订阅（零开销）。未受信任的项目规则在此显式告警，
    // 不进入下方 [`HookRuntime::build`] 的 `select_rules` 路径。
    if global.is_empty() && (project.is_empty() || !trusted) {
        if !project.is_empty() {
            warn_untrusted_project_rules(&project);
        }
        return None;
    }

    let map_ctx = session_ctx(project_path.to_string_lossy());
    let runtime = match handler {
        Some(handler) => {
            HookRuntime::build_with_handler(&global, &project, trusted, map_ctx, handler)
        }
        None => HookRuntime::build(&global, &project, trusted, map_ctx),
    };
    let runtime = Arc::new(runtime);
    subscribe_bus(Arc::clone(&runtime), bus);
    Some(runtime)
}

/// hook 运行时：持有执行器与映射上下文，向总线消费方提供分发、drain 与只读计数入口。
pub struct HookRuntime {
    executor: Executor,
    map_ctx: MapCtx,
    /// 是否接收新派发；drain 后置 `false`。
    accepting: AtomicBool,
    /// 进入运行时的 hook 事件数（设计 §15 `emitted`）。
    emitted: AtomicU64,
    /// 运行时丢弃的事件数（关停后到达 / 总线消费者滞后）。
    dropped: AtomicU64,
    /// 进程执行计数来源（默认 [`SpawnHandler`]）。
    exec_counters: Arc<dyn ExecCounters>,
    /// 生效规则摘要（供 `GetHookStats`）。
    rules_summary: Vec<RuleSummary>,
}

impl HookRuntime {
    /// 构建运行时（进程 Handler 为 [`SpawnHandler`]）。
    ///
    /// 全局规则全部进入执行集；项目规则**仅**在 `trusted` 为真时进入。**零规则**时
    /// 返回一个「空运行时不派发」的实例（不返回 `None`）——是否构建由调用方决定。
    /// `trusted` 由调用方经 [`project_rules_trusted`] / [`verify`] 得出。
    pub fn build(
        global_rules: &[HookRule],
        project_rules: &[HookRule],
        trusted: bool,
        map_ctx: MapCtx,
    ) -> Self {
        let project_path = map_ctx.project_path.clone();
        let selected = select_rules(global_rules, project_rules, trusted);
        let specs: HashMap<String, ProcessSpec> = selected
            .iter()
            .map(|rule| (rule.id.clone(), process_spec(rule, &project_path)))
            .collect();
        let handler = Arc::new(SpawnHandler::new(project_path, specs));
        let counters: Arc<dyn ExecCounters> = handler.clone();
        Self::assemble(&selected, map_ctx, handler, counters)
    }

    /// 以可注入 [`Handler`] 构建运行时（测试/内嵌 consumers 用）。
    ///
    /// 注入 handler 无进程计数 → 执行计数恒为零（[`NoopExecCounters`]）。
    pub fn build_with_handler(
        global_rules: &[HookRule],
        project_rules: &[HookRule],
        trusted: bool,
        map_ctx: MapCtx,
        handler: Arc<dyn Handler>,
    ) -> Self {
        let selected = select_rules(global_rules, project_rules, trusted);
        Self::assemble(&selected, map_ctx, handler, Arc::new(NoopExecCounters))
    }

    /// 以可注入 [`Handler`] **与**执行计数来源构建运行时（测试用）。
    pub fn build_with_handler_and_counters(
        global_rules: &[HookRule],
        project_rules: &[HookRule],
        trusted: bool,
        map_ctx: MapCtx,
        handler: Arc<dyn Handler>,
        exec_counters: Arc<dyn ExecCounters>,
    ) -> Self {
        let selected = select_rules(global_rules, project_rules, trusted);
        Self::assemble(&selected, map_ctx, handler, exec_counters)
    }

    /// 由已选规则集与 Handler 组装。
    fn assemble(
        selected: &[&HookRule],
        map_ctx: MapCtx,
        handler: Arc<dyn Handler>,
        exec_counters: Arc<dyn ExecCounters>,
    ) -> Self {
        let rules: Vec<DispatchRule> = selected.iter().map(|rule| dispatch_rule(rule)).collect();
        let rules_summary: Vec<RuleSummary> = selected
            .iter()
            .map(|rule| RuleSummary {
                id: rule.id.clone(),
                scope: rule.scope,
                enabled: rule.enabled,
            })
            .collect();
        Self {
            executor: Executor::new(rules, handler),
            map_ctx,
            accepting: AtomicBool::new(true),
            emitted: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            exec_counters,
            rules_summary,
        }
    }

    /// 分发一个总线事件。
    ///
    /// `Hook` 事件直接转为 [`DispatchInput`]（总线 `seq` 回填信封）；`Frame` 事件经
    /// [`map_frame`] 映射，未映射的帧忽略。`drain` 之后不再接收新派发（计为丢弃）。
    pub fn dispatch_event(&self, event: BusEvent, seq: u64) {
        if !self.accepting.load(Ordering::Acquire) {
            self.record_dropped(1);
            return;
        }
        let hook_event = match event {
            BusEvent::Hook(event) => event,
            BusEvent::Frame(frame) => match map_frame(&frame, &self.map_ctx) {
                Some(event) => event,
                None => return,
            },
        };
        self.dispatch_hook(hook_event, seq);
    }

    /// 直接派发已映射的 [`HookEvent`]（**不做 `accepting` 检查**）。
    ///
    /// 供 [`HookDrainHost::emit_terminal`] 在关停期绕过门控直投终态事件；普通总线
    /// 分发路径经 [`HookRuntime::dispatch_event`] 复用之。
    fn dispatch_hook(&self, hook_event: HookEvent, seq: u64) {
        self.emitted.fetch_add(1, Ordering::Relaxed);
        self.executor.dispatch(dispatch_input(hook_event, seq));
    }

    /// 记录 `count` 个被运行时丢弃的事件（总线消费者滞后等）。
    pub fn record_dropped(&self, count: u64) {
        self.dropped.fetch_add(count, Ordering::Relaxed);
    }

    /// 停止接收新派发，并在 `budget` 内尽力排空执行队列；返回是否在 budget 内排空。
    pub async fn drain(&self, budget: Duration) -> bool {
        self.accepting.store(false, Ordering::Release);
        self.executor.drain(budget).await
    }
}

impl HookStatsSource for HookRuntime {
    fn hook_stats(&self) -> HookStatsSnapshot {
        HookStatsSnapshot {
            emitted: self.emitted.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            executed: self.exec_counters.executed(),
            failed: self.exec_counters.failed(),
            timed_out: self.exec_counters.timed_out(),
            rules: self.rules_summary.clone(),
        }
    }
}

#[async_trait]
impl HookDrainHost for HookRuntime {
    async fn drain(&self, budget: Duration) {
        let _ = HookRuntime::drain(self, budget).await;
    }

    async fn emit_terminal(&self, event: HookEvent) {
        // 绕过 `accepting` 门控：drain 之后（accepting=false）仍能入队。
        self.dispatch_hook(event, 0);
    }
}

/// 规则收集 + 信任门控：全局全部，项目仅在受信任时并入。
fn select_rules<'a>(
    global_rules: &'a [HookRule],
    project_rules: &'a [HookRule],
    trusted: bool,
) -> Vec<&'a HookRule> {
    let mut selected: Vec<&HookRule> = global_rules.iter().collect();
    if trusted {
        selected.extend(project_rules.iter());
    } else if !project_rules.is_empty() {
        warn_untrusted_project_rules(project_rules);
    }
    selected
}

/// [`HookEvent`] → [`DispatchInput`]：回填总线 `seq`，提取 `matcher` 维度与 JSON 载荷。
fn dispatch_input(mut event: HookEvent, seq: u64) -> DispatchInput {
    event.context.seq = Some(seq);
    let mut input =
        DispatchInput::new(event.event_name()).with_source(source_str(event.context.source));
    if let Some(tool_name) = payload_tool_name(&event.payload) {
        input = input.with_tool_name(tool_name);
    }
    if let Some(kind) = payload_kind(&event.payload) {
        input = input.with_kind(kind);
    }
    input.with_payload(event.to_value().to_string())
}

/// 会话来源的 `matcher` 视图（与序列化拼写一致）。
fn source_str(source: SessionSource) -> &'static str {
    match source {
        SessionSource::Startup => "startup",
        SessionSource::Resume => "resume",
    }
}

/// 工具类事件携带的 `tool_name`。
fn payload_tool_name(payload: &HookPayload) -> Option<&str> {
    match payload {
        HookPayload::ToolCallRequested(p) => Some(p.tool_name.as_str()),
        HookPayload::PreToolUse(p) => Some(p.tool_name.as_str()),
        HookPayload::PostToolUse(p) => Some(p.tool_name.as_str()),
        HookPayload::PostToolUseFailure(p) => Some(p.tool_name.as_str()),
        _ => None,
    }
}

/// `PermissionRequest.kind` 的 `matcher` 视图。
fn payload_kind(payload: &HookPayload) -> Option<&'static str> {
    match payload {
        HookPayload::PermissionRequest(p) => Some(match p.kind {
            PermissionKind::Approval => "approval",
            PermissionKind::Question => "question",
        }),
        _ => None,
    }
}
#[cfg(test)]
#[path = "hook_runtime_tests.rs"]
mod tests;
