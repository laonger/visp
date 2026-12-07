//! `AgentEventFrame` → `HookEvent` 纯映射（设计 §6.2 事件表 / §6.4 事件通路）。
//!
//! 把 core 的**执行级**帧（工具调用、agent run 终结）按「执行级 vs 会话级」分层
//! 转换为冻结的 hook 契约事件。本模块**纯函数、无 IO、无副作用**：
//! 不发布总线、不读写环境、不 spawn 进程；`seq` 由总线发布点发放，故此处恒为 `None`。
//!
//! 只映射 daemon 转发任务可权威判定的帧。以下事件由各自宿主直接构造，
//! **不**经过本映射：`SessionStart`/`UserPromptSubmit`/`Stop`/`StopFailure`
//! （orchestrator）、`PermissionResult`/`SessionEnd`（daemon service）。

use visp_core::agent::{AgentEvent, AgentEventFrame, ToolOutcome};
use visp_hooks::{
    AgentRunEndPayload, AgentRunStatus, HookContext, HookEvent, HookEventName, HookPayload, Origin,
    PermissionKind, PermissionRequestPayload, PostToolUseFailurePayload, PostToolUsePayload,
    PreToolUsePayload, SessionSource, SubagentStopPayload, ToolCallRequestedPayload,
    VISP_HOOK_SCHEMA,
};

/// 映射所需的、无法从 [`AgentEventFrame`] 取得的上下文（设计 §6.2/§6.3）。
///
/// 各字段由**接线层**在真实来源处填充（daemon/orchestrator 绑定会话时写入）；
/// 本模块只做透传，不推导。缺省占位仅供测试与未接线路径使用。
#[derive(Debug, Clone)]
pub struct MapCtx {
    /// 信封 `cwd`（交付时的工作目录）。
    pub cwd: String,
    /// 信封 `source`：`{startup, resume}`。
    pub source: SessionSource,
    /// 信封 `origin`：`{tui, headless, other}`。
    pub origin: Origin,
    /// canonical 项目路径（交付时 `cwd` 与 `VISP_PROJECT_PATH` 的权威来源）。
    pub project_path: String,
}

impl Default for MapCtx {
    /// 缺省占位：空 `cwd`/`project_path`、`source=Startup`、`origin=Tui`。
    /// 真实值一律由接线层填充。
    fn default() -> Self {
        Self {
            cwd: String::new(),
            source: SessionSource::Startup,
            origin: Origin::Tui,
            project_path: String::new(),
        }
    }
}

/// 按帧类型映射为 hook 事件；不属 hook 域的帧返回 `None`（设计 §6.2 事件表）。
///
/// 分层规则（设计 §6.2 完成事件分层裁定 B）：
/// - 主 agent（`parent_session_id == None`）的 `Done` → 执行级 `AgentRunEnd`；
/// - 子 agent（`parent_session_id == Some`）的 `Done`/`Error` → 执行级 `SubagentStop`；
/// - 主 agent 的 `Error` **不**在此产出（会话级 `StopFailure` 由 orchestrator 发 `Hook`）。
pub fn map_frame(frame: &AgentEventFrame, ctx: &MapCtx) -> Option<HookEvent> {
    let event = match &frame.event {
        AgentEvent::ToolCallRequest {
            call_id, tool_name, ..
        } => make_hook(
            frame,
            ctx,
            HookEventName::ToolCallRequested,
            HookPayload::ToolCallRequested(ToolCallRequestedPayload {
                tool_use_id: call_id.clone(),
                tool_name: tool_name.clone(),
            }),
        ),
        AgentEvent::PreToolUse {
            call_id,
            tool_name,
            requires_approval,
        } => make_hook(
            frame,
            ctx,
            HookEventName::PreToolUse,
            HookPayload::PreToolUse(PreToolUsePayload {
                tool_use_id: call_id.clone(),
                tool_name: tool_name.clone(),
                requires_approval: *requires_approval,
            }),
        ),
        AgentEvent::ToolCallResult {
            call_id,
            tool_name,
            content,
            outcome,
            ..
        } => match outcome {
            ToolOutcome::Success => make_hook(
                frame,
                ctx,
                HookEventName::PostToolUse,
                HookPayload::PostToolUse(PostToolUsePayload {
                    tool_use_id: call_id.clone(),
                    tool_name: tool_name.clone(),
                    // 默认脱敏：原文仅在规则显式 include 时由交付层回填（设计 §8.4）。
                    tool_input: None,
                    tool_response: None,
                }),
            ),
            ToolOutcome::Failure => make_hook(
                frame,
                ctx,
                HookEventName::PostToolUseFailure,
                HookPayload::PostToolUseFailure(PostToolUseFailurePayload {
                    tool_use_id: call_id.clone(),
                    tool_name: tool_name.clone(),
                    message: content.clone(),
                    tool_input: None,
                    tool_response: None,
                }),
            ),
            // `denied` 由 `PermissionResult` 表达；`cancelled` 归 `Stop` 语义；
            // `truncated` 为参数畸形 —— 三者均**非**「工具执行完成」事实，
            // 不产出工具完成事件（设计 §6.2）。
            ToolOutcome::Denied | ToolOutcome::Cancelled | ToolOutcome::Truncated => return None,
        },
        AgentEvent::UserQuery {
            query_id,
            options,
            kind,
            ..
        } => make_hook(
            frame,
            ctx,
            HookEventName::PermissionRequest,
            HookPayload::PermissionRequest(PermissionRequestPayload {
                query_id: query_id.clone(),
                kind: core_permission_kind(*kind),
                options_count: options.len() as u64,
                // 默认脱敏：原文仅在规则显式 include 时由交付层回填（设计 §8.4）。
                message: None,
            }),
        ),
        AgentEvent::Done => match &frame.parent_session_id {
            None => make_hook(
                frame,
                ctx,
                HookEventName::AgentRunEnd,
                HookPayload::AgentRunEnd(AgentRunEndPayload {
                    status: AgentRunStatus::Completed,
                }),
            ),
            Some(parent) => subagent_stop(frame, ctx, parent, AgentRunStatus::Completed),
        },
        AgentEvent::Error { .. } => {
            // 主 agent 的错误是会话级 `StopFailure` 事实，由 orchestrator 在语义
            // 收敛后发 `Hook`；执行级映射不产出（设计 §6.2 完成事件分层）。
            let parent = frame.parent_session_id.as_ref()?;
            subagent_stop(frame, ctx, parent, AgentRunStatus::Failed)
        }
        // 其余帧（TextDelta/ThinkingBlock/Usage*/StatusUpdate/Image*/…）不属 hook 域。
        _ => return None,
    };
    Some(event)
}

/// core 侧 [`visp_core::agent::PermissionKind`] → 冻结契约 [`PermissionKind`]。
///
/// 两枚举取值域一一对应；显式转换以免 core 与 hooks 契约耦合。
fn core_permission_kind(kind: visp_core::agent::PermissionKind) -> PermissionKind {
    match kind {
        visp_core::agent::PermissionKind::Approval => PermissionKind::Approval,
        visp_core::agent::PermissionKind::Question => PermissionKind::Question,
    }
}

/// 构造子 agent 执行级完成事件（`Done`/`Error`，`parent` 由调用方保证为 `Some`）。
fn subagent_stop(
    frame: &AgentEventFrame,
    ctx: &MapCtx,
    parent_session_id: &str,
    status: AgentRunStatus,
) -> HookEvent {
    make_hook(
        frame,
        ctx,
        HookEventName::SubagentStop,
        HookPayload::SubagentStop(SubagentStopPayload {
            parent_session_id: parent_session_id.to_string(),
            agent_name: frame.agent_name.clone(),
            status,
        }),
    )
}

/// 组装「公共信封 + 逐事件载荷」。`seq` 由总线发布点发放，此处不产生。
fn make_hook(
    frame: &AgentEventFrame,
    ctx: &MapCtx,
    hook_event_name: HookEventName,
    payload: HookPayload,
) -> HookEvent {
    HookEvent {
        context: HookContext {
            schema: VISP_HOOK_SCHEMA,
            hook_event_name,
            session_id: frame.session_id.clone(),
            cwd: ctx.cwd.clone(),
            source: ctx.source,
            origin: ctx.origin,
            seq: None,
        },
        payload,
    }
}
#[cfg(test)]
#[path = "hook_map_tests.rs"]
mod tests;
