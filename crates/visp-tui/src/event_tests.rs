use super::*;
use crate::app::{AgentStatus, AppState, LineType};
use crate::connection::{ConnState, Recovered};
use crate::notify::{NotifyEngine, NotifyKind};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::time::Duration;
use visp_proto::visp::{
    ApprovalDecisionNotice, Done, Error, ServerMessage, TextDelta, UsageDelta, UserMessage,
    UserQuery, UserQueryNotice, reload_config_response, server_message,
};

fn make_done_msg(sid: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::Done(Done {
            session_id: sid.into(),
        })),
    }
}

fn make_error_msg(sid: &str, code: &str, msg: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::Error(Error {
            code: code.into(),
            message: msg.into(),
            session_id: sid.into(),
            agent_name: String::new(),
        })),
    }
}

/// Bug: 子 agent Done 时不应影响主 agent 的 generating 状态。
/// 修复前 set_generating(false) 作用于 active tab，切换 tab 后会误清其他 tab。
#[test]
fn test_sub_done_does_not_clear_main_generating() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    // 主 agent 正在运行
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".to_string());

    // 创建子 agent tab（正在运行）
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);
    app.tab_bar.tabs[1].generating = true;

    // 切换到子 agent tab
    app.tab_bar.activate(1);

    // 子 agent 完成
    handle_grpc_message(make_done_msg("sub1"), &mut app, &chat);

    // 子 tab generating 应为 false
    assert!(
        !app.tab_bar.tabs[1].generating,
        "sub tab generating should be false after its Done"
    );
    // 主 tab generating 仍应为 true
    assert!(
        app.tab_bar.tabs[0].generating,
        "main tab generating should remain true — sub Done must not affect it"
    );
    // 主 tab 的 current_request_id 不应被子 agent Done 清除
    assert_eq!(
        app.current_request_id,
        Some("req-1".to_string()),
        "current_request_id should not be cleared by sub agent Done"
    );
}

/// Bug: 主 agent Done 时不应影响子 agent 的 generating 状态。
#[tokio::test]
async fn test_main_done_does_not_clear_sub_generating() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    // 主 agent 正在运行
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".to_string());

    // 创建子 agent tab（正在运行）
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);
    app.tab_bar.tabs[1].generating = true;

    // 停留在子 agent tab
    app.tab_bar.activate(1);

    // 主 agent 完成
    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    // 主 tab generating 应为 false
    assert!(
        !app.tab_bar.tabs[0].generating,
        "main tab generating should be false after its Done"
    );
    // 子 tab generating 仍应为 true
    assert!(
        app.tab_bar.tabs[1].generating,
        "sub tab generating should remain true — main Done must not affect it"
    );
    // 主 tab 的 current_request_id 应被清除
    assert!(
        app.current_request_id.is_none(),
        "current_request_id should be cleared by main agent Done"
    );
}

/// 子 agent Error 不应清除主 agent 的 current_request_id。
#[test]
fn test_sub_error_does_not_clear_main_request_id() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".to_string());

    app.tab_bar.insert_sub_agent("sub1", "agentA", false);
    app.tab_bar.tabs[1].generating = true;

    // 停留在主 tab
    app.tab_bar.activate(0);

    // 子 agent 出错
    handle_grpc_message(
        make_error_msg("sub1", "ProviderError", "timeout"),
        &mut app,
        &chat,
    );

    // 子 tab generating 应为 false
    assert!(!app.tab_bar.tabs[1].generating);
    // 主 tab 的 current_request_id 不应被清除
    assert_eq!(
        app.current_request_id,
        Some("req-1".to_string()),
        "current_request_id should not be cleared by sub agent Error"
    );
}

/// stale_done_expected 只应跳过主 session 的 Done/Error，
/// 不应被子 session 的 Done/Error 消耗。
#[test]
fn test_stale_done_not_consumed_by_sub_done() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    // 模拟 Ctrl+C 后的 stale 状态
    app.stale_done_expected = true;
    app.tab_bar.tabs[0].generating = true;

    app.tab_bar.insert_sub_agent("sub1", "agentA", false);
    app.tab_bar.tabs[1].generating = true;

    // 子 agent Done 到来
    handle_grpc_message(make_done_msg("sub1"), &mut app, &chat);

    // stale_done_expected 仍应为 true（被子 Done 消耗了就错）
    assert!(
        app.stale_done_expected,
        "stale_done_expected should remain true — sub Done must not consume it"
    );
    // 子 tab generating 应为 false
    assert!(!app.tab_bar.tabs[1].generating);

    // 接着主 agent Done 到来 — 应被 stale 跳过
    handle_grpc_message(make_done_msg("main"), &mut app, &chat);
    assert!(
        !app.stale_done_expected,
        "stale_done_expected should be consumed by main Done"
    );
}

fn make_usage_delta_msg(sid: &str, output_tokens: u32) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::UsageDelta(UsageDelta {
            input_tokens: 0,
            output_tokens,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            session_id: sid.into(),
        })),
    }
}

/// UsageDelta 必须被分发到实时速率统计（此前落入 `_ => {}` 被忽略），
/// 且不参与结算累加。
#[test]
fn test_usage_delta_is_applied_to_stream_rate() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_usage_delta_msg("main", 12), &mut app, &chat);
    handle_grpc_message(make_usage_delta_msg("main", 8), &mut app, &chat);

    assert_eq!(app.tab_bar.tabs[0].stream_output_tokens, 20);
    assert_eq!(app.total_output_tokens, 0, "实时增量不得计入结算总量");
    assert!(app.active_tab().pending_usage.is_none());
}

// ── 通知挂接点（Wave 2）：Done 分支在 stale 守卫之后触发 BEL ──────────

#[test]
fn test_done_hookup_rings_for_main_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::Done).is_some(),
        "main session Done should trigger a notification"
    );
}

#[test]
fn test_done_hookup_skips_sub_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);

    handle_grpc_message(make_done_msg("sub1"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::Done).is_none(),
        "sub session Done must not ring"
    );
}

fn make_user_query_msg(sid: &str, message: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::UserQuery(UserQuery {
            query_id: "q-1".into(),
            message: message.into(),
            session_id: sid.into(),
            options: Vec::new(),
            allow_other: false,
            kind: 0,
        })),
    }
}

// ── 通知挂接点（计划 5a）：stale Done 不响铃、enabled=false 不响铃 ──

#[test]
fn test_done_hookup_skips_stale_done() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    // 模拟 Ctrl+C 后的 stale 状态：主 session Done 应被跳过且不响铃
    app.stale_done_expected = true;

    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::Done).is_none(),
        "stale Done（Cancel 语义）不得触发通知"
    );
    assert!(
        !app.stale_done_expected,
        "stale_done_expected 应被主 session Done 清除"
    );
}

#[test]
fn test_done_hookup_respects_disabled_engine() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, false, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::Done).is_none(),
        "enabled=false 时主 session Done 不得触发通知"
    );
}

// ── 通知挂接点（计划 5b）：UserQuery 仅主会话响铃，正文取 uq.message ──

#[test]
fn test_user_query_hookup_rings_for_main_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_user_query_msg("main", "approve?"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::UserQuery).is_some(),
        "主 session 的 UserQuery 应触发通知"
    );
}

#[test]
fn test_user_query_hookup_rings_for_empty_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_user_query_msg("", "approve?"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::UserQuery).is_some(),
        "session_id 为空的 UserQuery 应按主会话处理并触发通知"
    );
}

#[test]
fn test_user_query_hookup_skips_sub_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);

    handle_grpc_message(make_user_query_msg("sub1", "approve?"), &mut app, &chat);

    assert!(
        app.notify.last_sent_at(NotifyKind::UserQuery).is_none(),
        "子 session 的 UserQuery 不得触发通知"
    );
}

#[test]
fn test_user_query_hookup_still_builds_confirm_state() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_user_query_msg("main", "approve?"), &mut app, &chat);

    // 回归：通知挂接不得破坏 ConfirmState 构造
    let confirm = app
        .confirm
        .as_ref()
        .expect("UserQuery 应正常构造 ConfirmState");
    assert_eq!(confirm.query_id, "q-1");
    assert_eq!(confirm.message, "approve?");
    assert!(confirm.options.is_empty());
    assert_eq!(confirm.selected_index, 0);
    assert!(!confirm.other_active);
}

#[test]
fn test_user_query_hookup_uses_message_body() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.notify = NotifyEngine::new(true, None, true, true, true, Duration::ZERO);
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(
        make_user_query_msg("main", "需要审批：执行 bash 命令"),
        &mut app,
        &chat,
    );

    assert!(
        app.notify.last_sent_at(NotifyKind::UserQuery).is_some(),
        "非空 uq.message 应作为通知正文发出"
    );
}

// ── /reload 命令接入（计划 5a）──────────────────────────────

fn make_reload_item(category: &str, success: bool, message: &str) -> reload_config_response::Item {
    reload_config_response::Item {
        category: category.into(),
        success,
        message: message.into(),
        added: 0,
        modified: 0,
        deleted: 0,
        skipped: 0,
    }
}

/// 5a-1：`/reload` 置 pending 标志并在状态行提示 Reloading。
#[test]
fn test_reload_command_sets_pending_and_status() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    crate::command::handle("/reload", &mut app, &mut chat);

    assert!(app.pending_reload, "/reload 应置 pending_reload 标志");
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Status) && m.content.contains("Reloading")),
        "状态行应提示 Reloading"
    );
}

/// 5a-2：逐项结果渲染——成功用 Status、失败用 Error，并清除标志。
#[test]
fn test_reload_results_render_per_item_styles() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.pending_reload = true;

    let items = vec![
        make_reload_item("rules", true, "3 files"),
        make_reload_item("agents", false, "bad file"),
    ];
    apply_reload_results(&mut app, Ok(items));

    assert!(!app.pending_reload, "结果渲染后应清除 pending_reload 标志");
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Status)
                && m.content.contains("rules")
                && m.content.contains("3 files")),
        "成功条目应以 Status 样式渲染"
    );
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Error)
                && m.content.contains("agents")
                && m.content.contains("bad file")),
        "失败条目应以 Error 样式渲染"
    );
}

/// 5a-3：Tab 补全清单含 /reload。
#[test]
fn test_tab_completion_lists_reload() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.textarea = AppState::new_textarea();
    app.textarea.insert_str("/");

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Tab)),
        &mut app,
        &mut chat,
    );

    let tc = app
        .tab_completion
        .as_ref()
        .expect("输入 / 后按 Tab 应产生补全候选");
    assert!(
        tc.matches.iter().any(|c| c == "/reload"),
        "补全清单应含 /reload：{:?}",
        tc.matches
    );
}

/// 5a-5：断线期调用报错提示、无自动重试（单条错误 + 标志清除）。
#[test]
fn test_reload_rpc_error_reports_without_retry() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.pending_reload = true;

    apply_reload_results(&mut app, Err("daemon unreachable".into()));

    assert!(
        !app.pending_reload,
        "失败后应清除 pending_reload（不自动重试）"
    );
    let errors: Vec<_> = app
        .messages()
        .iter()
        .filter(|m| matches!(m.line_type, LineType::Error))
        .collect();
    assert_eq!(errors.len(), 1, "只应报一条错误，不得自动重试");
    assert!(errors[0].content.contains("daemon unreachable"));
}

// ── 重连状态机接线（计划 7b）────────────────────────────────

fn make_user_message(sid: &str, content: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::UserMessage(UserMessage {
            content: content.into(),
            session_id: sid.into(),
        })),
    }
}

/// 7b-1：recv()==None 不再退出，而是进入 Reconnecting（方向翻转）。
#[test]
fn test_stream_close_enters_reconnecting_not_quit() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());

    on_disconnect(&mut app, DisconnectReason::StreamClosed);

    assert!(!app.should_quit, "断线不得直接退出");
    assert_eq!(
        app.connection_state,
        ConnState::Reconnecting { attempt: 0 },
        "干净关闭应进入 Reconnecting"
    );
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Status) && m.content.contains("reconnecting")),
        "状态行应提示正在重连"
    );
}

/// 7b-2：重连成功 → send_join 回放帧渲染进主 tab。
#[test]
fn test_recovery_replay_renders_into_main_tab() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    apply_recovery(&mut app, Recovered::default());
    assert_eq!(app.connection_state, ConnState::Connected);

    // 新流经由 send_join 回放的历史帧
    handle_grpc_message(make_user_message("main", "历史回放内容"), &mut app, &chat);

    assert!(
        app.tab_bar.tabs[0]
            .messages
            .iter()
            .any(|m| matches!(m.line_type, LineType::User) && m.content.contains("历史回放内容")),
        "回放帧应渲染进主 tab"
    );
}

/// 7b-3：get_session 刷新 available_models / model_keys。
#[test]
fn test_recovery_refreshes_models() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.available_models = vec!["old".into()];

    apply_recovery(
        &mut app,
        Recovered {
            available_models: vec!["gpt-new".into()],
            model_keys: vec!["gpt-new-key".into()],
        },
    );

    assert_eq!(app.available_models, vec!["gpt-new".to_string()]);
    assert_eq!(app.model_keys, vec!["gpt-new-key".to_string()]);
}

/// 7b-4：重建流后本地 streaming 残留清零。
#[test]
fn test_recovery_clears_streaming_residue() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    {
        let tab = &mut app.tab_bar.tabs[0];
        tab.streaming_text = "残留文本".into();
        tab.generating = true;
        tab.stream_started_at = Some(std::time::Instant::now());
        tab.stream_output_tokens = 42;
        tab.pending_usage = Some((1, 2, 3, 4, 5));
        tab.last_stream_tps = Some(1.0);
        tab.last_stream_elapsed = Some(2.0);
    }
    app.current_request_id = Some("rid".into());

    apply_recovery(&mut app, Recovered::default());

    let tab = &app.tab_bar.tabs[0];
    assert!(tab.streaming_text.is_empty(), "streaming_text 应清零");
    assert!(!tab.generating, "generating 应复位");
    assert!(tab.stream_started_at.is_none());
    assert_eq!(tab.stream_output_tokens, 0);
    assert!(tab.pending_usage.is_none(), "pending_usage 应清零");
    assert!(tab.last_stream_tps.is_none());
    assert!(tab.last_stream_elapsed.is_none());
    assert!(app.current_request_id.is_none());
}

/// 7b-5：重连期间 Enter 提交 → 提示不发送不清空；重连成功后可正常发送。
#[test]
fn test_input_blocked_while_reconnecting() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.connection_state = ConnState::Reconnecting { attempt: 0 };
    app.textarea = AppState::new_textarea();
    app.textarea.insert_str("hello daemon");

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(
        app.messages().iter().any(
            |m| matches!(m.line_type, LineType::Error) && m.content.contains("未连接到 daemon")
        ),
        "重连期间 Enter 应提示未连接"
    );
    assert_eq!(
        app.textarea.lines().join("\n"),
        "hello daemon",
        "重连期间输入不得被清空"
    );
    assert!(!app.generating(), "重连期间不得发送（generating 不应置位）");
}

#[tokio::test]
async fn test_input_works_after_reconnected() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.connection_state = ConnState::Connected;
    app.textarea = AppState::new_textarea();
    app.textarea.insert_str("hello daemon");

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.generating(), "连接正常时应发送输入");
    assert!(
        app.textarea.lines().join("\n").is_empty(),
        "发送后应清空输入"
    );
}

/// 7b-6：断线时正在 generating → 显示「连接中断，生成已终止」。
#[test]
fn test_generation_interrupted_hint_on_disconnect() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.tab_bar.tabs[0].generating = true;
    app.tab_bar.tabs[0].streaming_text = "半截输出".into();

    on_disconnect(&mut app, DisconnectReason::StreamClosed);

    assert!(!app.tab_bar.tabs[0].generating, "断线应终止本地 generating");
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Error)
                && m.content.contains("连接中断，生成已终止")),
        "断线时正在生成应提示生成已终止"
    );
}

// ── 步骤 4b：SessionBusy 触发窗口（取消/重连）特征化（非红）──────

/// 特征化：Ctrl+C 取消后输入门禁确实放开（B1a/B1b 窗口存在性）。
#[tokio::test]
async fn test_ctrl_c_releases_input_gate() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".into());

    handle_key_event(
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut app,
        &mut chat,
    );

    assert!(!app.generating(), "Ctrl+C 后输入门禁应放开");
    assert!(app.stale_done_expected, "应标记 stale Done");
    assert!(
        app.current_request_id.is_none(),
        "应清除 current_request_id"
    );
}

/// 特征化：Esc 关闭确认框并取消后输入门禁确实放开（B1c 窗口存在性）。
#[tokio::test]
async fn test_esc_on_confirm_releases_input_gate() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".into());
    app.confirm = Some(crate::app::ConfirmState {
        query_id: "q-1".into(),
        message: "approve?".into(),
        options: Vec::new(),
        selected_index: 0,
        other_active: false,
        kind: visp_proto::visp::UserQueryKind::Approval,
        session_id: "main".into(),
    });

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Esc)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "Esc 应关闭确认框");
    assert!(!app.generating(), "Esc 取消后输入门禁应放开");
    assert!(app.stale_done_expected);
}

// ── 步骤 4c：event.rs 层 SessionBusy 不提前释放输入门禁 ──────────

/// event.rs 层：SessionBusy 不得提前 stop_generating / 清时钟 / 清 request_id，
/// 也不得把 tab 置为 Error（该帧继续走 route_frame，由既有特判渲染成一行 Status）。
#[test]
fn test_session_busy_does_not_release_input_gate() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    app.tab_bar.tabs[0].generating = true;
    app.tab_bar.tabs[0].stream_started_at = Some(std::time::Instant::now());
    app.current_request_id = Some("req-1".to_string());

    handle_grpc_message(
        make_error_msg("main", "SessionBusy", "正在生成，请稍候"),
        &mut app,
        &chat,
    );

    assert!(
        app.tab_bar.tabs[0].generating,
        "SessionBusy 不得 stop_generating（输入门禁保持关闭）"
    );
    assert_eq!(
        app.current_request_id,
        Some("req-1".to_string()),
        "SessionBusy 不得清空 current_request_id"
    );
    assert!(
        app.tab_bar.tabs[0].stream_started_at.is_some(),
        "SessionBusy 不得清空 stream_started_at（时钟保留）"
    );
    assert_ne!(
        app.tab_bar.tabs[0].status,
        AgentStatus::Error,
        "SessionBusy 不得把 tab 置为 Error"
    );
}

/// 非 SessionBusy 错误码仍按原行为提前释放门禁并清 request_id（不回归）。
#[test]
fn test_other_error_still_stops_generating() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    app.tab_bar.tabs[0].generating = true;
    app.tab_bar.tabs[0].stream_started_at = Some(std::time::Instant::now());
    app.current_request_id = Some("req-1".to_string());

    handle_grpc_message(
        make_error_msg("main", "SessionNotActive", "会话已结束"),
        &mut app,
        &chat,
    );

    assert!(
        !app.tab_bar.tabs[0].generating,
        "其它错误码仍应 stop_generating"
    );
    assert!(
        app.current_request_id.is_none(),
        "其它错误码仍应清空 current_request_id"
    );
}

/// stale_done_expected 早退优先于 SessionBusy 特判：仍被消费且不释放门禁（不回归）。
#[test]
fn test_stale_session_busy_still_early_returns() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    app.stale_done_expected = true;
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".to_string());

    handle_grpc_message(
        make_error_msg("main", "SessionBusy", "正在生成，请稍候"),
        &mut app,
        &chat,
    );

    assert!(!app.stale_done_expected, "stale 守卫应被消费（早退生效）");
    assert!(
        app.tab_bar.tabs[0].generating,
        "stale 早退不得 stop_generating"
    );
}

// ── idle 看门狗接线（计划 7c）────────────────────────────────

/// 7c-2：探测失败/超时 → 进入 Reconnecting（看门狗入口）。
#[test]
fn test_watchdog_probe_failure_enters_reconnecting() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());

    let outcome = apply_probe_result(&mut app, false);

    assert_eq!(outcome, ProbeOutcome::Reconnect);
    assert_eq!(app.connection_state, ConnState::Reconnecting { attempt: 0 });
    assert!(
        app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Status)
                && m.content.contains("Daemon unresponsive")),
        "探测失败应提示 daemon 无响应并进入重连"
    );
}

/// 7c-3：探测成功 → 重置 idle 计时、不迁移状态（周期探测稳态）。
#[test]
fn test_watchdog_probe_success_resets_without_migration() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());

    let outcome = apply_probe_result(&mut app, true);

    assert_eq!(outcome, ProbeOutcome::Reset);
    assert_eq!(
        app.connection_state,
        ConnState::Connected,
        "探测成功不得重建"
    );
}

/// 7c 负向：重连期间到达的陈旧探测结果被忽略（不产生第三路径）。
#[test]
fn test_watchdog_stale_probe_result_ignored() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.connection_state = ConnState::Reconnecting { attempt: 3 };

    assert_eq!(apply_probe_result(&mut app, true), ProbeOutcome::Ignored);
    assert_eq!(
        app.connection_state,
        ConnState::Reconnecting { attempt: 3 },
        "重连期间的陈旧探测成功不得迁回 Connected"
    );
}

// ── 步骤 7b：/compact pending 门禁与 transient 状态行 ────────────

fn make_status_update_msg(sid: &str, message: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::StatusUpdate(
            visp_proto::visp::StatusUpdate {
                message: message.into(),
                session_id: sid.into(),
                agent_name: String::new(),
                user_inputs: vec![],
                view_only: false,
            },
        )),
    }
}

/// 7b-1：提交 `/compact` 后置 generating 门禁（与 `/init*` 同模式），
/// 文本原样发给 daemon，本地不执行。
#[tokio::test]
async fn compact_sets_pending() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    crate::command::handle("/compact", &mut app, &mut chat);

    assert!(
        app.generating(),
        "/compact 应置 generating（等待 daemon 终态帧）"
    );
    assert_eq!(app.messages().len(), 1, "只应回显一行用户消息");
    assert_eq!(app.messages()[0].line_type, LineType::User);
    assert_eq!(app.messages()[0].content, "/compact");
}

/// 7b-2：daemon 的 StatusUpdate 渲染为一行 transient 状态，
/// 不写入 message 列表（因此不进历史、不被回放）。
#[test]
fn status_update_renders_transient() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(
        make_status_update_msg("main", "已压缩 12 条消息"),
        &mut app,
        &chat,
    );

    assert_eq!(
        app.active_tab().transient_status.as_deref(),
        Some("已压缩 12 条消息"),
        "状态文本应作为 transient 行保存"
    );
    assert!(
        app.messages().is_empty(),
        "transient 状态不得写入 message 列表"
    );
}

/// 7b-3：`/compact` 成功后 Done 复位 generating，transient 行保留可见。
#[tokio::test]
async fn done_after_compact_resets_generating() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    crate::command::handle("/compact", &mut app, &mut chat);
    handle_grpc_message(
        make_status_update_msg("main", "已压缩 12 条消息"),
        &mut app,
        &chat,
    );
    assert!(app.generating());

    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    assert!(
        !app.generating(),
        "Done 后 generating 必须复位，否则门禁卡死"
    );
    assert_eq!(
        app.active_tab().transient_status.as_deref(),
        Some("已压缩 12 条消息"),
        "终态状态行在 Done 后仍可见"
    );
}

/// 压缩回显：system 段 TextDelta 后紧跟 UserMessage，必须是两个独立块
/// （assistant 行 + user 行），不能合并成一段 assistant 文本。
#[test]
fn compaction_echo_system_then_user_renders_two_blocks() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    handle_grpc_message(
        ServerMessage {
            payload: Some(server_message::Payload::TextDelta(TextDelta {
                delta: "── 摘要请求 · system ──\n你是摘要助手".into(),
                session_id: "main".into(),
                agent_name: String::new(),
            })),
        },
        &mut app,
        &chat,
    );
    handle_grpc_message(make_user_message("main", "摘要输入正文"), &mut app, &chat);

    let messages = &app.tab_bar.tabs[0].messages;
    assert_eq!(messages.len(), 2, "应为独立的两行：{messages:?}");
    assert!(matches!(messages[0].line_type, LineType::Assistant));
    assert!(messages[0].content.contains("摘要请求 · system"));
    assert!(matches!(messages[1].line_type, LineType::User));
    assert_eq!(messages[1].content, "摘要输入正文");
}

/// 压缩回显的 assistant 块结束边界：空 UserMessage 只 flush，不新增行，
/// 使摘要正文与本回合后续回复渲染成两个独立 assistant 块。
#[test]
fn compaction_echo_boundary_splits_summary_from_response() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    for delta in ["摘要正文", "", "真实回复"] {
        let payload = if delta.is_empty() {
            server_message::Payload::UserMessage(UserMessage {
                content: String::new(),
                session_id: "main".into(),
            })
        } else {
            server_message::Payload::TextDelta(TextDelta {
                delta: delta.into(),
                session_id: "main".into(),
                agent_name: String::new(),
            })
        };
        handle_grpc_message(
            ServerMessage {
                payload: Some(payload),
            },
            &mut app,
            &chat,
        );
    }
    handle_grpc_message(make_done_msg("main"), &mut app, &chat);

    let messages = &app.tab_bar.tabs[0].messages;
    assert_eq!(messages.len(), 2, "摘要与后续回复应为两块：{messages:?}");
    assert!(
        messages
            .iter()
            .all(|m| matches!(m.line_type, LineType::Assistant))
    );
    assert_eq!(messages[0].content, "摘要正文");
    assert_eq!(messages[1].content, "真实回复");
}

/// 7b-4：`/compact` 失败走错误帧同样复位 generating（不卡死）。
#[tokio::test]
async fn error_after_compact_resets_generating() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    crate::command::handle("/compact", &mut app, &mut chat);
    assert!(app.generating());

    handle_grpc_message(
        make_error_msg("main", "CompactionFailed", "摘要失败"),
        &mut app,
        &chat,
    );

    assert!(
        !app.generating(),
        "错误帧后 generating 必须复位，否则门禁卡死"
    );
}

// ── UserQuery 选择 Other 后回显自定义指令 ───────────────────────

/// 构造一个处于 Other 输入态的确认框（与 event.rs 中的分支一致）。
fn make_other_confirm(query_id: &str) -> crate::app::ConfirmState {
    crate::app::ConfirmState {
        query_id: query_id.into(),
        message: "请选择".into(),
        options: vec!["A".into(), "B".into()],
        selected_index: 2, // 指向 Other
        other_active: true,
        kind: visp_proto::visp::UserQueryKind::Question,
        session_id: "main".into(),
    }
}

/// Other 提交非空文本后，应以 User 块回显该内容。
#[tokio::test]
async fn test_other_response_echoes_user_message() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_other_confirm("q-1"));
    let before = app.messages().len();

    app.textarea = AppState::new_textarea();
    app.textarea.insert_str("custom instruction");
    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "提交后确认框应关闭");
    let messages = app.messages();
    let last = messages.last().expect("应新增用户块");
    assert!(matches!(last.line_type, LineType::User), "应为 User 块");
    assert_eq!(last.content, "custom instruction");
    assert_eq!(messages.len(), before + 1, "只新增一个用户块");
}

/// Other 提交空白文本后，不应渲染空的 User 块。
#[tokio::test]
async fn test_other_response_blank_not_echoed() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_other_confirm("q-2"));
    let before = app.messages().len();

    app.textarea = AppState::new_textarea();
    app.textarea.insert_str("   ");
    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "提交后确认框应关闭");
    assert_eq!(app.messages().len(), before, "空白内容不应新增 User 块");
}

// ── UserQuery 预定义选项 / 工具审批回复的回显 ───────────────────

/// 构造带预定义选项的确认框（`selected_index` 指向具体选项）。
fn make_options_confirm(
    query_id: &str,
    options: &[&str],
    selected_index: usize,
) -> crate::app::ConfirmState {
    crate::app::ConfirmState {
        query_id: query_id.into(),
        message: "请选择".into(),
        options: options.iter().map(|s| s.to_string()).collect(),
        selected_index,
        other_active: false,
        kind: visp_proto::visp::UserQueryKind::Question,
        session_id: "main".into(),
    }
}

/// 构造工具审批确认框（options 为空，固定 Approve / Deny / Always Allow）。
fn make_approval_confirm(query_id: &str, selected_index: usize) -> crate::app::ConfirmState {
    crate::app::ConfirmState {
        query_id: query_id.into(),
        message: "Allow tool: bash()?".into(),
        options: Vec::new(),
        selected_index,
        other_active: false,
        kind: visp_proto::visp::UserQueryKind::Approval,
        session_id: "main".into(),
    }
}

/// 选择预定义选项后，应以 User 块回显该选项原文（与 daemon 落库一致）。
#[tokio::test]
async fn test_predefined_option_echoes_option_text() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_options_confirm("q-opt", &["Red", "Blue"], 1));
    let before = app.messages().len();

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "提交后确认框应关闭");
    let messages = app.messages();
    assert_eq!(messages.len(), before + 1, "应只新增一个用户块");
    let last = messages.last().expect("应新增用户块");
    assert!(matches!(last.line_type, LineType::User), "应为 User 块");
    assert_eq!(last.content, "Blue", "内容应等于所选选项原文");
}

/// 工具审批选 Approve 后应回显 Approve 标签的审批块。
#[tokio::test]
async fn test_tool_approval_approve_echoes_label() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_approval_confirm("q-appr", 0));
    let before = app.messages().len();

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "提交后确认框应关闭");
    let messages = app.messages();
    assert_eq!(messages.len(), before + 1, "应只新增一个审批块");
    let last = messages.last().expect("应新增审批块");
    assert!(
        matches!(last.line_type, LineType::Approval),
        "应为 Approval 块"
    );
    assert_eq!(
        last.content,
        format!("⚖ {} · bash", crate::ui::APPROVE_LABEL),
        "实时回显应与回放同款审批块（含工具名）"
    );
}

/// 工具审批选 Deny 后应回显 Deny 标签块。
#[tokio::test]
async fn test_tool_approval_deny_echoes_label() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_approval_confirm("q-deny", 1));
    let before = app.messages().len();

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "提交后确认框应关闭");
    let messages = app.messages();
    assert_eq!(messages.len(), before + 1, "应只新增一个审批块");
    let last = messages.last().expect("应新增审批块");
    assert!(
        matches!(last.line_type, LineType::Approval),
        "应为 Approval 块"
    );
    assert_eq!(
        last.content,
        format!("⚖ {} · bash", crate::ui::DENY_LABEL),
        "实时回显应与回放同款审批块（含工具名）"
    );
}

/// P2-25：提问（kind=Question）的 Esc 回显并发送 Cancel，不误标成 Deny。
#[tokio::test]
async fn esc_on_question_yields_cancel() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let (mut chat, mut rx) = ChatHandle::new_mock_with_rx("main");
    // 零选项自由提问处于输入态，Esc 也应直接取消。
    app.confirm = Some(crate::app::ConfirmState {
        query_id: "q-cancel".into(),
        message: "你的名字？".into(),
        options: Vec::new(),
        selected_index: 0,
        other_active: true,
        kind: visp_proto::visp::UserQueryKind::Question,
        session_id: "main".into(),
    });

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Esc)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "Esc 应关闭确认框");
    let last = app.messages().last().expect("应回显取消块");
    assert!(
        matches!(last.line_type, LineType::User),
        "提问取消应为 User 块而非 Approval 块"
    );
    assert_eq!(last.content, "Cancel");

    // 实际发出的回复：-1 + "Cancel"（daemon 据此落库非空文本）。
    let sent = tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .expect("应收到 UserResponse")
        .expect("channel 不应关闭");
    match sent.payload {
        Some(visp_proto::visp::client_message::Payload::UserResponse(resp)) => {
            assert_eq!(resp.query_id, "q-cancel");
            assert_eq!(resp.selected_index, -1);
            assert_eq!(resp.text, "Cancel");
        }
        other => panic!("expected UserResponse, got {other:?}"),
    }
}

/// P2-25：审批（kind=Approval）的 Esc 仍为 Deny，回显与发送保持一致。
#[tokio::test]
async fn esc_on_approval_yields_deny() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let (mut chat, mut rx) = ChatHandle::new_mock_with_rx("main");
    app.confirm = Some(make_approval_confirm("q-approval-esc", 0));

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Esc)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "Esc 应关闭确认框");
    let last = app.messages().last().expect("应回显拒绝块");
    assert!(matches!(last.line_type, LineType::Approval));
    assert_eq!(last.content, format!("⚖ {} · bash", crate::ui::DENY_LABEL));

    let sent = tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .expect("应收到 UserResponse")
        .expect("channel 不应关闭");
    match sent.payload {
        Some(visp_proto::visp::client_message::Payload::UserResponse(resp)) => {
            assert_eq!(resp.query_id, "q-approval-esc");
            assert_eq!(resp.selected_index, 1);
            assert_eq!(resp.text, "");
        }
        other => panic!("expected UserResponse, got {other:?}"),
    }
}

/// Esc 拒绝工具审批时也应回显 Deny 标签的审批块。
#[tokio::test]
async fn test_esc_reject_echoes_deny_label() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.confirm = Some(make_approval_confirm("q-esc", 0));
    let before = app.messages().len();

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Esc)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "Esc 应关闭确认框");
    let messages = app.messages();
    assert_eq!(messages.len(), before + 1, "应只新增一个审批块");
    let last = messages.last().expect("应新增审批块");
    assert!(
        matches!(last.line_type, LineType::Approval),
        "应为 Approval 块"
    );
    assert_eq!(
        last.content,
        format!("⚖ {} · bash", crate::ui::DENY_LABEL),
        "Esc 拒绝回显应与回放同款审批块（含工具名）"
    );
}

// ── 问题块与审批块的渲染（实时 + 回放） ───────────────────────

/// 构造提问模式的 UserQuery（非空 options + allow_other）。
fn make_question_query_msg(sid: &str) -> ServerMessage {
    ServerMessage {
        payload: Some(server_message::Payload::UserQuery(UserQuery {
            query_id: "q-question".into(),
            message: "Pick one".into(),
            session_id: sid.into(),
            options: vec!["A".into(), "B".into()],
            allow_other: true,
            kind: visp_proto::visp::UserQueryKind::Question as i32,
        })),
    }
}

/// 实时提问：问题块先入对话区，答案 User 块紧随其后。
#[tokio::test]
async fn test_user_query_question_block_precedes_answer() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    handle_grpc_message(make_question_query_msg("main"), &mut app, &chat);
    assert!(app.confirm.is_some(), "提问模式应弹出确认框");

    let messages = app.messages();
    assert_eq!(messages.len(), 4, "问题块应有 1 行提问 + 2 选项 + 1 Other");
    assert!(
        messages
            .iter()
            .all(|m| matches!(m.line_type, LineType::Question)),
        "问题块各行都应渲染为 Question"
    );
    assert_eq!(messages[0].content, "❓ Pick one");
    assert_eq!(messages[1].content, "  • A");
    assert_eq!(messages[2].content, "  • B");
    assert_eq!(messages[3].content, "  • Other（自定义输入）");

    // 回车选择第一项：答案 User 块必须排在问题块之后。
    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );
    let messages = app.messages();
    assert_eq!(messages.len(), 5, "只新增一个答案块");
    assert_eq!(messages[4].content, "A");
    assert!(
        matches!(messages[4].line_type, LineType::User),
        "问题的答案应为 User 块"
    );
}

/// 实时工具审批：不渲染问题块，决策回显为 Approval 块。
#[tokio::test]
async fn test_user_query_approval_has_no_question_block() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    handle_grpc_message(
        make_user_query_msg("main", "Allow tool: bash()?"),
        &mut app,
        &chat,
    );
    assert!(app.confirm.is_some(), "审批模式应弹出确认框");
    assert!(
        !app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Question)),
        "工具审批不应额外渲染问题块"
    );
    assert_eq!(app.messages().len(), 0);

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );
    let last = app.messages().last().expect("应新增审批块");
    assert!(
        matches!(last.line_type, LineType::Approval),
        "审批决策应为 Approval 块"
    );
    assert_eq!(
        last.content,
        format!("⚖ {} · bash", crate::ui::APPROVE_LABEL),
        "实时审批回显应为与回放同款的审批块"
    );
}

/// P1-13：同一审批的实时回显与断线回放块文本逐字一致。
#[tokio::test]
async fn live_and_replay_render_identical_block() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);

    // 实时：子 agent 的审批查询，Approve 后回显。
    let live_msg = ServerMessage {
        payload: Some(server_message::Payload::UserQuery(UserQuery {
            query_id: "tc-1".into(),
            message: "Allow tool: bash(ls)?".into(),
            session_id: "sub1".into(),
            options: Vec::new(),
            allow_other: false,
            kind: visp_proto::visp::UserQueryKind::Approval as i32,
        })),
    };
    handle_grpc_message(live_msg, &mut app, &chat);
    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    let idx = app
        .tab_bar
        .find_index_by_session("sub1")
        .expect("子会话 tab 应存在");
    let live = app.tab_bar.tabs[idx]
        .messages
        .last()
        .expect("实时回显块")
        .content
        .clone();

    // 回放：同一审批的 ApprovalDecisionNotice。
    let replay_msg = ServerMessage {
        payload: Some(server_message::Payload::ApprovalDecision(
            ApprovalDecisionNotice {
                tool_name: "bash".into(),
                tool_call_id: "tc-1".into(),
                decision: "approve".into(),
                detail: String::new(),
                session_id: "sub1".into(),
            },
        )),
    };
    handle_grpc_message(replay_msg, &mut app, &chat);
    let replay = app.tab_bar.tabs[idx]
        .messages
        .last()
        .expect("回放审批块")
        .content
        .clone();

    assert_eq!(live, replay, "实时与回放审批块文本必须逐字一致");
    assert_eq!(live, format!("⚖ {} · bash", crate::ui::APPROVE_LABEL));
}

/// P1-13：ConfirmState 携带 session_id，回复回显路由到对应会话而非主 tab。
#[tokio::test]
async fn confirm_state_routes_by_session() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.tab_bar.insert_sub_agent("sub1", "agentA", false);
    let main_before = app.tab_bar.tabs[0].messages.len();

    let msg = ServerMessage {
        payload: Some(server_message::Payload::UserQuery(UserQuery {
            query_id: "tc-2".into(),
            message: "Allow tool: bash(ls)?".into(),
            session_id: "sub1".into(),
            options: Vec::new(),
            allow_other: false,
            kind: visp_proto::visp::UserQueryKind::Approval as i32,
        })),
    };
    handle_grpc_message(msg, &mut app, &chat);
    assert_eq!(app.confirm.as_ref().expect("应有确认框").session_id, "sub1");

    handle_key_event(
        Event::Key(KeyEvent::from(KeyCode::Enter)),
        &mut app,
        &mut chat,
    );

    let idx = app
        .tab_bar
        .find_index_by_session("sub1")
        .expect("子会话 tab 应存在");
    assert_eq!(
        app.tab_bar.tabs[idx].messages.len(),
        1,
        "回显应落在子会话 tab"
    );
    assert_eq!(
        app.tab_bar.tabs[0].messages.len(),
        main_before,
        "主 tab 不应收到子 agent 的审批回显"
    );
}

/// P1-12：零选项自由提问按 kind=Question 渲染问题块与输入提示，不显示审批按钮。
#[tokio::test]
async fn question_kind_renders_without_approve_hint() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");
    let msg = ServerMessage {
        payload: Some(server_message::Payload::UserQuery(UserQuery {
            query_id: "q-free".into(),
            message: "你的名字？".into(),
            session_id: "main".into(),
            options: Vec::new(),
            allow_other: false,
            kind: visp_proto::visp::UserQueryKind::Question as i32,
        })),
    };

    handle_grpc_message(msg, &mut app, &chat);

    let confirm = app.confirm.as_ref().expect("提问应弹出确认框");
    assert_eq!(confirm.kind, visp_proto::visp::UserQueryKind::Question);
    assert!(
        confirm.other_active,
        "零选项自由提问应直接进入输入态，否则用户无从作答"
    );
    assert!(
        crate::ui::confirm_option_labels(confirm).is_empty(),
        "提问不应渲染 Approve/Deny/Always Allow"
    );

    // 问题块进入对话区：只有一行提问，没有选项行。
    assert_eq!(app.messages().len(), 1);
    assert!(matches!(app.messages()[0].line_type, LineType::Question));
    assert_eq!(app.messages()[0].content, "❓ 你的名字？");
}

/// P1-12：proto 缺省 kind=0 必须按审批处理（旧客户端/旧数据兼容）。
#[tokio::test]
async fn default_kind_is_approval() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");

    // make_user_query_msg 不设置 kind（proto 默认 0）。
    handle_grpc_message(
        make_user_query_msg("main", "Allow tool: bash()?"),
        &mut app,
        &chat,
    );

    let confirm = app.confirm.as_ref().expect("审批应弹出确认框");
    assert_eq!(confirm.kind, visp_proto::visp::UserQueryKind::Approval);
    assert!(!confirm.other_active, "审批不应直接进入输入态");
    assert_eq!(
        crate::ui::confirm_option_labels(confirm),
        crate::ui::approval_options(),
        "缺省 kind 应显示审批选项"
    );
    assert!(
        !app.messages()
            .iter()
            .any(|m| matches!(m.line_type, LineType::Question)),
        "审批不推问题块"
    );
}

/// 回放 UserQueryNotice：渲染只读问题块（含选项与 Other 行），不进入确认状态。
#[test]
fn test_replay_user_query_notice_renders_question_block() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");
    let msg = ServerMessage {
        payload: Some(server_message::Payload::UserQueryNotice(UserQueryNotice {
            message: "Pick one".into(),
            options: vec!["A".into(), "B".into()],
            allow_other: true,
            kind: 0,
            session_id: "main".into(),
        })),
    };

    handle_grpc_message(msg, &mut app, &chat);

    assert!(app.confirm.is_none(), "回放 notice 不得进入确认状态");
    let messages = app.messages();
    assert_eq!(messages.len(), 4, "应为 1 行提问 + 2 选项 + 1 Other");
    assert!(
        messages
            .iter()
            .all(|m| matches!(m.line_type, LineType::Question))
    );
    assert_eq!(messages[0].content, "❓ Pick one");
    assert_eq!(messages[1].content, "  • A");
    assert_eq!(messages[2].content, "  • B");
    assert_eq!(messages[3].content, "  • Other（自定义输入）");
}

/// 回放 ApprovalDecisionNotice：渲染决策块，detail 以括号附加、工具名后缀。
#[test]
fn test_replay_approval_notice_renders_detail_and_tool() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");
    let msg = ServerMessage {
        payload: Some(server_message::Payload::ApprovalDecision(
            ApprovalDecisionNotice {
                tool_name: "bash".into(),
                tool_call_id: "call-1".into(),
                decision: "deny".into(),
                detail: "timeout_or_cancel".into(),
                session_id: "main".into(),
            },
        )),
    };

    handle_grpc_message(msg, &mut app, &chat);

    let last = app.messages().last().expect("应新增审批块");
    assert!(matches!(last.line_type, LineType::Approval));
    assert_eq!(
        last.content,
        format!("⚖ {}（timeout_or_cancel） · bash", crate::ui::DENY_LABEL)
    );
}

/// 回放中断审批：渲染「已中断（未响应审批）」，不携带内部 detail（P1-14）。
#[test]
fn replay_interrupted_approval_renders_not_responded() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");
    let msg = ServerMessage {
        payload: Some(server_message::Payload::ApprovalDecision(
            ApprovalDecisionNotice {
                tool_name: "bash".into(),
                tool_call_id: "call-1".into(),
                decision: "interrupted".into(),
                detail: "timeout_or_cancel".into(),
                session_id: "main".into(),
            },
        )),
    };

    handle_grpc_message(msg, &mut app, &chat);

    let last = app.messages().last().expect("应新增审批块");
    assert!(matches!(last.line_type, LineType::Approval));
    assert_eq!(last.content, "⚖ 已中断（未响应审批） · bash");
}

/// 回放未知 decision：原样显示在审批块中。
#[test]
fn test_replay_approval_notice_unknown_decision_is_raw() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let chat = ChatHandle::new_mock("main");
    let msg = ServerMessage {
        payload: Some(server_message::Payload::ApprovalDecision(
            ApprovalDecisionNotice {
                tool_name: String::new(),
                tool_call_id: String::new(),
                decision: "maybe".into(),
                detail: String::new(),
                session_id: "main".into(),
            },
        )),
    };

    handle_grpc_message(msg, &mut app, &chat);

    let last = app.messages().last().expect("应新增审批块");
    assert!(matches!(last.line_type, LineType::Approval));
    assert_eq!(last.content, "⚖ maybe");
}

/// Ctrl+C 中断未响应的审批：回显「已中断（未响应审批）」审批块，
/// 而不是冒充成用户显式 Deny（P1-14）。
#[tokio::test]
async fn interrupt_with_pending_approval_echoes_interrupted() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");
    app.tab_bar.tabs[0].generating = true;
    app.current_request_id = Some("req-1".into());
    app.confirm = Some(make_approval_confirm("q-cancel", 1));
    let before = app.messages().len();

    handle_key_event(
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut app,
        &mut chat,
    );

    assert!(app.confirm.is_none(), "Ctrl+C 应关闭确认框");
    let messages = app.messages();
    assert_eq!(messages.len(), before + 1, "应回显一个中断审批块");
    let last = messages.last().expect("应新增中断审批块");
    assert!(
        matches!(last.line_type, LineType::Approval),
        "中断回显应为 Approval 块"
    );
    assert!(
        last.content.contains("已中断"),
        "回显应标注已中断，实际：{}",
        last.content
    );
    assert!(
        last.content.contains("bash"),
        "回显应保留工具名，实际：{}",
        last.content
    );
}
