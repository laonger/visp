use super::*;

/// `/exit` 与 Ctrl-D 行为一致：置 should_quit 让主循环退出。
/// （cancel 由 ChatHandle::send_cancel 内部 tokio::spawn 发出，
/// mock 的接收端已丢弃，结构上不便断言；此处只验证置位。）
#[tokio::test]
async fn test_exit_sets_should_quit() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    handle("/exit", &mut app, &mut chat);

    assert!(app.should_quit, "/exit 应置 should_quit");
    // 本地命令不产生聊天记录
    assert!(app.messages().is_empty(), "/exit 不应新增消息行");
}

/// 带尾随参数时仍识别为 /exit（按首 token 匹配）。
#[tokio::test]
async fn test_exit_with_args_sets_should_quit() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    handle("/exit now", &mut app, &mut chat);

    assert!(app.should_quit, "/exit <args> 也应退出");
}

/// 其他本地命令不得误置退出标志。
#[test]
fn test_other_local_commands_do_not_quit() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    let mut chat = ChatHandle::new_mock("main");

    handle("/clear", &mut app, &mut chat);
    assert!(!app.should_quit, "/clear 不应退出");

    handle("/help", &mut app, &mut chat);
    assert!(!app.should_quit, "/help 不应退出");
    assert!(app.show_help, "/help 应切换帮助弹窗");
}
