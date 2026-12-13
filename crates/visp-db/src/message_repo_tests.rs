use super::*;
use crate::schema::Migrator;
use crate::session_repo::SessionRepo;
use std::collections::HashSet;
use visp_core::provider::LlmConfig;
use visp_core::session::{Session, SessionStatus};

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();
    conn
}

fn insert_session(conn: &Connection, id: &str) {
    let session = Session {
        id: id.to_string(),
        project_path: "/tmp".into(),
        status: SessionStatus::Idle,
        created_at: std::time::Instant::now(),
        created_at_unix: Some(1700000000000),
        history: vec![],
        last_user_message: None,
        config: LlmConfig::default(),
        system_prompt_template: "default".into(),
        approved_tools: HashSet::new(),
        agent_name: "default".into(),
        parent_id: None,
        parent_tool_call_id: None,
        permission: vec![],
    };
    SessionRepo::insert(conn, &session).unwrap();
}

#[test]
fn test_insert_message() {
    let conn = setup();
    insert_session(&conn, "ses-msg-1");

    let msg = Message::user("hello");
    let id = MessageRepo::insert(&conn, "ses-msg-1", &msg).unwrap();
    assert!(id > 0);
}

#[test]
fn test_get_messages() {
    let conn = setup();
    insert_session(&conn, "ses-msg-2");

    let msg1 = Message::user("hello");
    let msg2 = Message::assistant("world");
    MessageRepo::insert(&conn, "ses-msg-2", &msg1).unwrap();
    MessageRepo::insert(&conn, "ses-msg-2", &msg2).unwrap();

    let messages = MessageRepo::get_by_session(&conn, "ses-msg-2").unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content, "hello");
    assert_eq!(messages[1].content, "world");
}

#[test]
fn test_get_messages_empty() {
    let conn = setup();
    insert_session(&conn, "ses-empty");
    let messages = MessageRepo::get_by_session(&conn, "ses-empty").unwrap();
    assert!(messages.is_empty());
}

#[test]
fn test_get_messages_unknown_session() {
    let conn = setup();
    let messages = MessageRepo::get_by_session(&conn, "nonexistent").unwrap();
    assert!(messages.is_empty());
}

#[test]
fn test_messages_ordered_by_id() {
    let conn = setup();
    insert_session(&conn, "ses-order");

    let msgs = vec![
        Message::user("first"),
        Message::assistant("second"),
        Message::user("third"),
    ];
    for msg in &msgs {
        MessageRepo::insert(&conn, "ses-order", msg).unwrap();
    }

    let loaded = MessageRepo::get_by_session(&conn, "ses-order").unwrap();
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded[0].content, "first");
    assert_eq!(loaded[1].content, "second");
    assert_eq!(loaded[2].content, "third");
}

#[test]
fn test_message_type_preserved() {
    let conn = setup();
    insert_session(&conn, "ses-type");

    let msgs: Vec<Message> = vec![
        Message::user("user msg"),
        Message::system("system msg"),
        Message::assistant("assistant msg"),
        Message::tool("tool result", "call_1"),
        Message::thinking("thinking content"),
        Message::tool_call(vec![]),
        Message::error("error msg"),
        Message::status("status msg"),
    ];

    let kinds: Vec<MessageType> = msgs.iter().map(|m| m.kind.clone()).collect();

    for msg in &msgs {
        MessageRepo::insert(&conn, "ses-type", msg).unwrap();
    }

    let loaded = MessageRepo::get_by_session(&conn, "ses-type").unwrap();
    let loaded_kinds: Vec<MessageType> = loaded.iter().map(|m| m.kind.clone()).collect();

    assert_eq!(loaded_kinds, kinds);
}

#[test]
fn test_delete_by_session() {
    let conn = setup();
    insert_session(&conn, "ses-del");

    MessageRepo::insert(&conn, "ses-del", &Message::user("m1")).unwrap();
    MessageRepo::insert(&conn, "ses-del", &Message::user("m2")).unwrap();
    assert_eq!(
        MessageRepo::get_by_session(&conn, "ses-del").unwrap().len(),
        2
    );

    MessageRepo::delete_by_session(&conn, "ses-del").unwrap();
    assert_eq!(
        MessageRepo::get_by_session(&conn, "ses-del").unwrap().len(),
        0
    );
}

#[test]
fn test_tool_calls_json_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-tcj-1");

    let msg = Message {
        role: Role::Assistant,
        kind: MessageType::ToolCall,
        message_id: 0,
        tool_name: None,
        content: String::new(),
        pruned_original: None,
        tool_call_id: None,
        tool_calls: Some(vec![
            visp_core::message::ToolCallRequest {
                id: "call_abc123".to_string(),
                name: "search".to_string(),
                arguments: r#"{"query":"test"}"#.to_string(),
            },
            visp_core::message::ToolCallRequest {
                id: "call_def456".to_string(),
                name: "read_file".to_string(),
                arguments: r#"{"path":"/tmp/test"}"#.to_string(),
            },
        ]),
        tool_call_count: None,
        extra_blocks: None,
        skip_context: false,
        estimated_tokens: 0,
        actual_tokens_input: None,
        actual_tokens_output: None,
        actual_cache_read: None,
        actual_cache_write: None,
        actual_cost: None,
        provider_metadata: None,
        tool_result_is_error: None,
        tool_result_duration_ms: None,
        created_at: None,
        images: Vec::new(),
        user_query: None,
    };

    MessageRepo::insert(&conn, "ses-tcj-1", &msg).unwrap();
    let loaded = MessageRepo::get_by_session(&conn, "ses-tcj-1").unwrap();
    assert_eq!(loaded.len(), 1);

    let restored = &loaded[0];
    let calls = restored.tool_calls.as_ref().unwrap();
    assert_eq!(calls.len(), 2, "should restore both tool_calls");
    assert_eq!(calls[0].id, "call_abc123");
    assert_eq!(calls[0].name, "search");
    assert_eq!(calls[0].arguments, r#"{"query":"test"}"#);
    assert_eq!(calls[1].id, "call_def456");
    assert_eq!(calls[1].name, "read_file");
    assert_eq!(calls[1].arguments, r#"{"path":"/tmp/test"}"#);
}

#[test]
fn test_tool_calls_json_empty_calls() {
    let conn = setup();
    insert_session(&conn, "ses-tcj-2");

    // Message with kind=ToolCall but no tool_calls
    let msg = Message {
        role: Role::Assistant,
        kind: MessageType::ToolCall,
        message_id: 0,
        tool_name: None,
        content: "text".to_string(),
        pruned_original: None,
        tool_call_id: None,
        tool_calls: None,
        tool_call_count: None,
        extra_blocks: None,
        skip_context: false,
        estimated_tokens: 0,
        actual_tokens_input: None,
        actual_tokens_output: None,
        actual_cache_read: None,
        actual_cache_write: None,
        actual_cost: None,
        provider_metadata: None,
        tool_result_is_error: None,
        tool_result_duration_ms: None,
        created_at: None,
        images: Vec::new(),
        user_query: None,
    };

    MessageRepo::insert(&conn, "ses-tcj-2", &msg).unwrap();
    let loaded = MessageRepo::get_by_session(&conn, "ses-tcj-2").unwrap();
    assert!(loaded[0].tool_calls.is_none());
}

#[test]
fn test_tool_calls_json_v1_fallback() {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();
    insert_session(&conn, "ses-tcj-3");

    // Insert manually using raw SQL to simulate v1 data (no tool_calls_json)
    conn.execute(
        "INSERT INTO message (session_id, role, type, content, tool_call_id, tool_name, tool_arguments, tool_calls_json, tool_result_is_error, tool_result_duration_ms, estimated_tokens, extra_blocks, provider_metadata, actual_tokens_input, actual_tokens_output, actual_cache_read, actual_cache_write, actual_cost, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        rusqlite::params![
            "ses-tcj-3",
            "assistant",
            "tool_call",
            "",
            Option::<String>::None, // tool_call_id
            "search",
            r#"{"query":"test"}"#,
            Option::<i64>::None, // tool_result_is_error
            Option::<i64>::None, // tool_result_duration_ms
            0_i64,              // estimated_tokens
            Option::<String>::None, // extra_blocks
            Option::<String>::None, // provider_metadata
            Option::<i64>::None, // actual_tokens_input
            Option::<i64>::None, // actual_tokens_output
            Option::<i64>::None, // actual_cache_read
            Option::<i64>::None, // actual_cache_write
            Option::<f64>::None, // actual_cost
            1700000000000_i64,   // created_at
        ],
    )
    .unwrap();

    // Load via normal API (should fall back to v1 logic)
    let loaded = MessageRepo::get_by_session(&conn, "ses-tcj-3").unwrap();
    assert_eq!(loaded.len(), 1);
    let calls = loaded[0].tool_calls.as_ref().unwrap();
    assert_eq!(calls.len(), 1, "v1 fallback should reconstruct single call");
    assert_eq!(calls[0].name, "search");
    assert_eq!(calls[0].arguments, r#"{"query":"test"}"#);
    // v1 data has empty tool_call_id
    assert_eq!(calls[0].id, "");
}

#[test]
fn last_user_message_skips_skip_context() {
    let conn = setup();
    insert_session(&conn, "ses-last-skip");

    MessageRepo::insert(&conn, "ses-last-skip", &Message::user("real question")).unwrap();
    // /compact 摘要指令以 skip_context=true 落库，不应被当成用户最后一句话。
    let summary = Message {
        skip_context: true,
        ..Message::user("summarize the conversation")
    };
    MessageRepo::insert(&conn, "ses-last-skip", &summary).unwrap();

    let last = MessageRepo::get_last_user_message(&conn, "ses-last-skip").unwrap();
    assert_eq!(last, Some("real question".to_string()));
}

#[test]
fn test_get_last_user_message() {
    let conn = setup();
    insert_session(&conn, "ses-last-msg");

    // 插入一些消息
    MessageRepo::insert(&conn, "ses-last-msg", &Message::user("hello")).unwrap();
    MessageRepo::insert(&conn, "ses-last-msg", &Message::assistant("hi there")).unwrap();
    MessageRepo::insert(&conn, "ses-last-msg", &Message::user("second question")).unwrap();

    let last = MessageRepo::get_last_user_message(&conn, "ses-last-msg").unwrap();
    assert_eq!(last, Some("second question".to_string()));
}

#[test]
fn test_get_last_user_message_empty() {
    let conn = setup();
    insert_session(&conn, "ses-empty-msg");

    let last = MessageRepo::get_last_user_message(&conn, "ses-empty-msg").unwrap();
    assert_eq!(last, None);
}

#[test]
fn test_get_last_user_message_truncated() {
    let conn = setup();
    insert_session(&conn, "ses-long-msg");

    let long_msg = "a".repeat(100);
    MessageRepo::insert(&conn, "ses-long-msg", &Message::user(&long_msg)).unwrap();

    let last = MessageRepo::get_last_user_message(&conn, "ses-long-msg").unwrap();
    let expected = format!("{}...", "a".repeat(80));
    assert_eq!(last, Some(expected));
}

#[test]
fn test_skip_context_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-sk-1");

    // Insert a message with skip_context: true
    let skip_msg = Message {
        skip_context: true,
        ..Message::user("skip me")
    };
    MessageRepo::insert(&conn, "ses-sk-1", &skip_msg).unwrap();

    // Insert a normal message with skip_context: false (default)
    let normal_msg = Message::user("keep me");
    MessageRepo::insert(&conn, "ses-sk-1", &normal_msg).unwrap();

    // Load and verify
    let loaded = MessageRepo::get_by_session(&conn, "ses-sk-1").unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].content, "skip me");
    assert!(
        loaded[0].skip_context,
        "first message should have skip_context=true"
    );
    assert_eq!(loaded[1].content, "keep me");
    assert!(
        !loaded[1].skip_context,
        "second message should have skip_context=false"
    );
}

#[test]
fn test_skip_context_v2_default() {
    let conn = setup();
    insert_session(&conn, "ses-sk-2");

    // Insert raw SQL without skip_context column — v2 backward compat
    conn.execute(
        "INSERT INTO message (session_id, role, type, content, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params!["ses-sk-2", "user", "user", "legacy msg", 1700000000000_i64],
    )
    .unwrap();

    // Load and verify skip_context defaulted to false
    let loaded = MessageRepo::get_by_session(&conn, "ses-sk-2").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].content, "legacy msg");
    assert!(
        !loaded[0].skip_context,
        "v2 legacy data should default to false"
    );
}

#[test]
fn test_images_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-img-1");

    let mut msg = Message::user("describe this image");
    msg.images = vec![
        visp_core::message::ImageData {
            path: "/tmp/test.png".to_string(),
            base64: "iVBORw0KGgo=".to_string(),
            mime_type: "image/png".to_string(),
        },
        visp_core::message::ImageData {
            path: "/tmp/test2.jpg".to_string(),
            base64: "/9j/4AAQ".to_string(),
            mime_type: "image/jpeg".to_string(),
        },
    ];
    MessageRepo::insert(&conn, "ses-img-1", &msg).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-img-1").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].images.len(), 2);
    assert_eq!(loaded[0].images[0].path, "/tmp/test.png");
    assert_eq!(loaded[0].images[0].base64, "iVBORw0KGgo=");
    assert_eq!(loaded[0].images[0].mime_type, "image/png");
    assert_eq!(loaded[0].images[1].path, "/tmp/test2.jpg");
    assert_eq!(loaded[0].images[1].mime_type, "image/jpeg");
}

#[test]
fn test_images_empty_default() {
    let conn = setup();
    insert_session(&conn, "ses-img-2");

    let msg = Message::user("no images here");
    MessageRepo::insert(&conn, "ses-img-2", &msg).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-img-2").unwrap();
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].images.is_empty());
}

#[test]
fn test_tool_result_is_error_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-tie-1");

    // 错误的 tool result：tool_result_is_error = Some(true)
    let err_msg = Message::tool("File not found", "call_err");
    let mut err_msg = err_msg;
    err_msg.tool_result_is_error = Some(true);
    err_msg.tool_result_duration_ms = Some(123);
    MessageRepo::insert(&conn, "ses-tie-1", &err_msg).unwrap();

    // 成功的 tool result：tool_result_is_error = Some(false)
    let ok_msg = Message::tool("done", "call_ok");
    let mut ok_msg = ok_msg;
    ok_msg.tool_result_is_error = Some(false);
    MessageRepo::insert(&conn, "ses-tie-1", &ok_msg).unwrap();

    // 未设置标志的 tool result（旧行为）：保持 None
    let legacy_msg = Message::tool("legacy", "call_legacy");
    MessageRepo::insert(&conn, "ses-tie-1", &legacy_msg).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-tie-1").unwrap();
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded[0].tool_result_is_error, Some(true));
    assert_eq!(loaded[0].tool_result_duration_ms, Some(123));
    assert_eq!(loaded[0].content, "File not found");
    assert_eq!(loaded[1].tool_result_is_error, Some(false));
    assert_eq!(
        loaded[2].tool_result_is_error, None,
        "legacy row keeps NULL"
    );
}

#[test]
fn test_tool_result_tool_name_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-tn-1");

    let mut msg = Message::tool("file content", "call_read");
    msg.tool_name = Some("read_file".to_string());
    MessageRepo::insert(&conn, "ses-tn-1", &msg).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-tn-1").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].tool_name.as_deref(), Some("read_file"));
    // message_id 不落库，读回为默认 0
    assert_eq!(loaded[0].message_id, 0);
}

#[test]
fn test_tool_result_without_tool_name_reads_none() {
    let conn = setup();
    insert_session(&conn, "ses-tn-2");

    // 旧数据：tool 结果行没有 tool_name，读回应为 None 且不报错
    MessageRepo::insert(
        &conn,
        "ses-tn-2",
        &Message::tool("legacy output", "call_old"),
    )
    .unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-tn-2").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].tool_name, None);
}

#[test]
fn test_user_query_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-uq-1");

    let mut msg = Message::assistant("请选择继续方式");
    msg.user_query = Some(visp_core::message::UserQueryInfo {
        message: "要执行哪个操作？".to_string(),
        options: vec!["继续".to_string(), "取消".to_string()],
        allow_other: true,
        kind: visp_core::agent::PermissionKind::Question,
    });
    MessageRepo::insert(&conn, "ses-uq-1", &msg).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-uq-1").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_query, msg.user_query);
}

#[test]
fn test_user_query_absent_reads_none() {
    let conn = setup();
    insert_session(&conn, "ses-uq-2");

    MessageRepo::insert(&conn, "ses-uq-2", &Message::assistant("普通回复")).unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-uq-2").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_query, None);
}

#[test]
fn test_user_query_invalid_json_reads_none() {
    let conn = setup();
    insert_session(&conn, "ses-uq-3");

    // 手工写入损坏的 JSON：整行仍能读出，user_query 退化为 None
    conn.execute(
        "INSERT INTO message (session_id, role, type, content, user_query_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            "ses-uq-3",
            "assistant",
            "text",
            "damaged",
            "{not json",
            1700000000000_i64
        ],
    )
    .unwrap();

    let loaded = MessageRepo::get_by_session(&conn, "ses-uq-3").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].content, "damaged");
    assert_eq!(loaded[0].user_query, None);
}
