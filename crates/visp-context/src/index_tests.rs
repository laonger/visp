//! `ContextIndex` 索引测试。

use super::*;

fn completed(message_id: u64, tool: &str, args: &str, output: &str) -> ContextEvent {
    ContextEvent::ToolCompleted {
        message_id,
        tool_name: tool.to_string(),
        arguments_json: args.to_string(),
        output: output.to_string(),
    }
}

#[test]
fn tool_completed_creates_active_entry() {
    let index = ContextIndex::new();
    index.handle(completed(
        7,
        "grep",
        r#"{"pattern":"foo","path":"src"}"#,
        "src/lib.rs:1: foo",
    ));

    assert_eq!(index.len(), 1);
    let entry = index.entries().pop().expect("应有一个条目");
    assert_eq!(entry.state, EntryState::Active);
    assert_eq!(entry.message_id, 7);
    assert_eq!(entry.tool_name, "grep");
    assert!(entry.prunable);
    assert_eq!(entry.created_revision, 0);
    assert!(matches!(entry.resource, Some(ResourceRef::Query { .. })));
}

#[test]
fn entries_for_path_returns_all_reads() {
    let index = ContextIndex::new();
    index.handle(completed(1, "read_file", r#"{"path":"./src/lib.rs"}"#, "a"));
    index.handle(completed(2, "read_file", r#"{"path":"src/lib.rs"}"#, "b"));
    index.handle(completed(3, "read_file", r#"{"path":"src/main.rs"}"#, "c"));

    let ids = index.entries_for_path("src/lib.rs");
    assert_eq!(ids.len(), 2, "同路径（归一化后）两条都应命中");
    assert!(index.entries_for_path("src/main.rs").len() == 1);
}

#[test]
fn same_fingerprint_hits_existing_entries() {
    let index = ContextIndex::new();
    let args = r#"{"pattern":"needle","path":"src"}"#;
    index.handle(completed(1, "grep", args, "same output"));
    index.handle(completed(2, "grep", args, "same output"));

    let fingerprint = index.entries()[0].fingerprint.expect("查询类应有指纹");
    let ids = index.entries_for_fingerprint(fingerprint);
    assert_eq!(ids.len(), 2);
}

#[test]
fn concurrent_read_write_smoke() {
    use std::sync::Arc;

    let index = Arc::new(ContextIndex::new());
    let mut threads = Vec::new();
    for worker in 0..4u64 {
        let index = Arc::clone(&index);
        threads.push(std::thread::spawn(move || {
            for i in 0..25u64 {
                index.handle(completed(
                    worker * 100 + i,
                    "glob",
                    r#"{"pattern":"*.rs"}"#,
                    "src/lib.rs",
                ));
                let _ = index.len();
                let _ = index.current_revision();
                let _ = index.entries_for_path("src/lib.rs");
            }
        }));
    }
    for thread in threads {
        thread.join().expect("线程不应 panic");
    }

    assert_eq!(index.len(), 100);
}

#[test]
fn entry_and_message_lookup_are_bidirectional() {
    let index = ContextIndex::new();
    index.handle(completed(42, "read_file", r#"{"path":"a.txt"}"#, "content"));

    let ids = index.entries_for_message(42);
    assert_eq!(ids.len(), 1);
    let entry = index.entry(ids[0]).expect("条目应存在");
    assert_eq!(entry.message_id, 42);
    assert_eq!(entry.id, ids[0]);
}

// ---- 事件处理与参数提取（3b） ----

#[test]
fn file_written_marks_path_reads_stale_and_bumps_revision() {
    let index = ContextIndex::new();
    index.handle(completed(1, "read_file", r#"{"path":"./src/a.rs"}"#, "old"));
    index.handle(completed(2, "read_file", r#"{"path":"src/b.rs"}"#, "b"));
    let revision_before = index.current_revision().0;

    index.handle(ContextEvent::FileWritten {
        path: "src/a.rs".to_string(),
    });

    assert_eq!(index.current_revision().0, revision_before + 1);
    let a = index
        .entry(index.entries_for_path("src/a.rs")[0])
        .expect("a 条目应存在");
    assert_eq!(a.state, EntryState::Stale);
    assert_eq!(a.last_write_revision, Some(revision_before + 1));

    let b = index
        .entry(index.entries_for_path("src/b.rs")[0])
        .expect("b 条目应存在");
    assert_eq!(b.state, EntryState::Active, "其他路径不受影响");

    assert_eq!(index.path_version("src/a.rs"), None, "路径版本应作废");
}

#[test]
fn workspace_changed_marks_queries_stale_but_not_file_reads() {
    let index = ContextIndex::new();
    index.handle(completed(
        1,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "content",
    ));
    index.handle(completed(
        2,
        "grep",
        r#"{"pattern":"foo","path":"src"}"#,
        "match",
    ));
    index.handle(completed(3, "bash", r#"{"command":"cargo test"}"#, "ok"));
    let revision_before = index.current_revision().0;

    index.handle(ContextEvent::WorkspaceChanged);

    assert_eq!(index.current_revision().0, revision_before + 1);
    let file_entry = index
        .entry(index.entries_for_path("src/a.rs")[0])
        .expect("文件读取条目应存在");
    assert_eq!(
        file_entry.state,
        EntryState::Active,
        "D1：bash 不失效文件读取"
    );

    let query_entry = index
        .entry(index.entries_for_message(2)[0])
        .expect("查询条目应存在");
    assert_eq!(query_entry.state, EntryState::Stale);

    let command_entry = index
        .entry(index.entries_for_message(3)[0])
        .expect("命令条目应存在");
    assert_eq!(
        command_entry.state,
        EntryState::Active,
        "命令类不因 revision 标记 Stale"
    );
}

#[test]
fn same_revision_same_fingerprint_supersedes_old_entry() {
    let index = ContextIndex::new();
    let args = r#"{"pattern":"needle","path":"src"}"#;
    index.handle(completed(1, "grep", args, "same output"));
    index.handle(completed(2, "grep", args, "same output"));

    let old = index
        .entry(index.entries_for_message(1)[0])
        .expect("旧条目应存在");
    let new = index
        .entry(index.entries_for_message(2)[0])
        .expect("新条目应存在");

    assert_eq!(old.state, EntryState::Superseded);
    assert_eq!(old.superseded_by, Some(new.id));
    assert_eq!(new.state, EntryState::Active);
}

#[test]
fn same_fingerprint_across_revisions_not_superseded() {
    let index = ContextIndex::new();
    let args = r#"{"pattern":"needle","path":"src"}"#;
    index.handle(completed(1, "grep", args, "same output"));
    // 任意路径写入推进 revision，但不影响该查询条目的状态
    index.handle(ContextEvent::FileWritten {
        path: "src/unrelated.rs".to_string(),
    });
    index.handle(completed(2, "grep", args, "same output"));

    let old = index
        .entry(index.entries_for_message(1)[0])
        .expect("旧条目应存在");
    assert_eq!(old.state, EntryState::Active, "跨 revision 相同指纹不去重");
    assert_eq!(old.superseded_by, None);

    let new = index
        .entry(index.entries_for_message(2)[0])
        .expect("新条目应存在");
    assert_eq!(new.state, EntryState::Active);
}

#[test]
fn command_entries_are_not_superseded_by_fingerprint() {
    let index = ContextIndex::new();
    let args = r#"{"command":"ls"}"#;
    index.handle(completed(1, "bash", args, "out"));
    index.handle(completed(2, "bash", args, "out"));

    let first = index
        .entry(index.entries_for_message(1)[0])
        .expect("第一条命令应存在");
    let second = index
        .entry(index.entries_for_message(2)[0])
        .expect("第二条命令应存在");
    assert_eq!(first.state, EntryState::Active);
    assert_eq!(second.state, EntryState::Active);
    assert_eq!(first.fingerprint, second.fingerprint);
}

#[test]
fn argument_parse_failure_degrades_to_non_prunable() {
    let index = ContextIndex::new();
    index.handle(completed(1, "grep", "not json", "whatever"));
    index.handle(completed(2, "bash", r#"{"not_command":"x"}"#, "x"));

    for entry in index.entries() {
        assert_eq!(entry.state, EntryState::Active);
        assert!(entry.resource.is_none(), "降级条目无 ResourceRef");
        assert!(entry.fingerprint.is_none(), "降级条目无指纹");
        assert!(!entry.prunable, "降级条目永不可剪");
    }
}

#[test]
fn read_entry_records_version_hash_and_line_range() {
    let index = ContextIndex::new();
    index.handle(completed(
        1,
        "read_file",
        r#"{"path":"./Cargo.toml"}"#,
        "full",
    ));
    index.handle(completed(
        2,
        "read_file",
        r#"{"path":"Cargo.toml","start_line":10,"end_line":20}"#,
        "partial",
    ));
    index.handle(completed(
        3,
        "read_file",
        r#"{"path":"Cargo.toml","start_line":5}"#,
        "from-five",
    ));

    let full = index.entry(index.entries_for_message(1)[0]).unwrap();
    match full.resource {
        Some(ResourceRef::File {
            version_hash,
            line_range,
            ..
        }) => {
            assert_eq!(version_hash, hash_text("full"));
            assert_eq!(line_range, None);
        }
        other => panic!("应为 File 资源，实际为 {other:?}"),
    }
    assert_eq!(
        index.path_version("Cargo.toml"),
        Some(hash_text("from-five"))
    );

    let partial = index.entry(index.entries_for_message(2)[0]).unwrap();
    match partial.resource {
        Some(ResourceRef::File {
            version_hash,
            line_range,
            ..
        }) => {
            assert_eq!(version_hash, hash_text("partial"));
            assert_eq!(line_range, Some((10, 20)));
        }
        other => panic!("应为 File 资源，实际为 {other:?}"),
    }

    let start_only = index.entry(index.entries_for_message(3)[0]).unwrap();
    match start_only.resource {
        Some(ResourceRef::File { line_range, .. }) => {
            assert_eq!(line_range, Some((5, u64::MAX)));
        }
        other => panic!("应为 File 资源，实际为 {other:?}"),
    }
}

#[test]
fn readonly_tool_completion_does_not_bump_revision() {
    let index = ContextIndex::new();
    index.handle(completed(1, "read_file", r#"{"path":"a.rs"}"#, "a"));
    index.handle(completed(2, "grep", r#"{"pattern":"x"}"#, "x"));
    index.handle(completed(3, "glob", r#"{"pattern":"*.rs"}"#, "x"));
    index.handle(completed(4, "list_files", r#"{"path":"src"}"#, "x"));
    index.handle(completed(
        5,
        "fetch_web",
        r#"{"url":"https://example.com"}"#,
        "x",
    ));
    index.handle(completed(
        6,
        "codegraph_search",
        r#"{"query":"ContextIndex"}"#,
        "x",
    ));
    index.handle(completed(7, "skill", r#"{"name":"rust-tag"}"#, "x"));

    assert_eq!(index.len(), 7);
    assert_eq!(index.current_revision().0, 0, "只读工具不递增 revision");
}

// ---- 会话恢复重建（3c） ----

fn tool_call(id: &str, name: &str, arguments: &str) -> Message {
    visp_core::message::Message::tool_call(vec![visp_core::message::ToolCallRequest {
        id: id.to_string(),
        name: name.to_string(),
        arguments: arguments.to_string(),
    }])
}

fn tool_result(output: &str, call_id: &str, message_id: u64) -> Message {
    let mut message = Message::tool(output, call_id);
    message.message_id = message_id;
    message
}

fn read_edit_read_history() -> Vec<Message> {
    vec![
        tool_call("c1", "read_file", r#"{"path":"src/a.rs"}"#),
        tool_result("v1", "c1", 1),
        tool_call("c2", "edit_file", r#"{"path":"src/a.rs"}"#),
        tool_result("v2-edited", "c2", 3),
        tool_call("c3", "read_file", r#"{"path":"src/a.rs"}"#),
        tool_result("v3", "c3", 5),
    ]
}

#[test]
fn rebuild_recovers_entries_and_version_relationships() {
    let index = ContextIndex::rebuild(&read_edit_read_history());

    assert_eq!(index.len(), 3);
    let read_ids = index.entries_for_path("src/a.rs");
    assert_eq!(read_ids.len(), 2, "两次 read_file 都应重建");

    let first = index.entry(read_ids[0]).expect("第一次读取应存在");
    let second = index.entry(read_ids[1]).expect("第二次读取应存在");
    match (&first.resource, &second.resource) {
        (
            Some(ResourceRef::File {
                version_hash: v1, ..
            }),
            Some(ResourceRef::File {
                version_hash: v3, ..
            }),
        ) => {
            assert_eq!(*v1, hash_text("v1"));
            assert_eq!(*v3, hash_text("v3"));
            assert_ne!(v1, v3, "edit 前后的读取版本应不同");
        }
        other => panic!("应为两次 File 读取，实际为 {other:?}"),
    }

    // edit 条目本身不可剪裁，但会触发路径版本登记。
    let edit = index
        .entry(index.entries_for_message(3)[0])
        .expect("edit 条目应存在");
    assert_eq!(edit.tool_name, "edit_file");
    assert!(edit.resource.is_none());
    assert!(!edit.prunable);

    // 最后一次读取重新登记了路径版本。
    assert_eq!(index.path_version("src/a.rs"), Some(hash_text("v3")));
}

#[test]
fn rebuild_edit_registers_path_version() {
    let history = vec![
        tool_call("c1", "read_file", r#"{"path":"src/a.rs"}"#),
        tool_result("v1", "c1", 1),
        tool_call("c2", "write_file", r#"{"path":"src/a.rs"}"#),
        tool_result("v2-written", "c2", 3),
    ];
    let index = ContextIndex::rebuild(&history);

    // 没有后续读取时，路径版本来自 write 的输出内容。
    assert_eq!(
        index.path_version("src/a.rs"),
        Some(hash_text("v2-written"))
    );
    let read = index
        .entry(index.entries_for_message(1)[0])
        .expect("读取条目应存在");
    match read.resource {
        Some(ResourceRef::File { version_hash, .. }) => {
            assert_eq!(version_hash, hash_text("v1"));
        }
        other => panic!("应为 File 资源，实际为 {other:?}"),
    }
}

#[test]
fn rebuild_starts_at_revision_zero() {
    let index = ContextIndex::rebuild(&read_edit_read_history());

    assert_eq!(index.current_revision().0, 0);
    for entry in index.entries() {
        assert_eq!(entry.created_revision, 0, "恢复后首轮不应误标 Stale");
        assert_eq!(entry.last_write_revision, None);
    }
}

#[test]
fn rebuild_argument_parse_failure_degrades() {
    let history = vec![
        tool_call("c1", "grep", "not json"),
        tool_result("whatever", "c1", 1),
        tool_call("c2", "read_file", r#"{"path":"src/a.rs"}"#),
        tool_result("content", "c2", 3),
    ];
    let index = ContextIndex::rebuild(&history);

    assert_eq!(index.len(), 2);
    let degraded = index
        .entry(index.entries_for_message(1)[0])
        .expect("降级条目应存在");
    assert!(degraded.resource.is_none());
    assert!(degraded.fingerprint.is_none());
    assert!(!degraded.prunable);

    let normal = index
        .entry(index.entries_for_message(3)[0])
        .expect("正常条目应存在");
    assert!(normal.prunable);
}

#[test]
fn rebuilt_entries_are_all_active() {
    let index = ContextIndex::rebuild(&read_edit_read_history());

    for entry in index.entries() {
        assert_eq!(entry.state, EntryState::Active);
        assert_eq!(entry.superseded_by, None);
    }
}

#[test]
fn mark_pruned_transitions_and_keeps_revision() {
    let index = ContextIndex::new();
    index.handle(completed(1, "read_file", r#"{"path":"a.rs"}"#, "a"));
    index.handle(completed(2, "grep", r#"{"pattern":"x"}"#, "hit"));
    index.handle(completed(3, "read_file", r#"{"path":"b.rs"}"#, "b"));
    // 写 a.rs 使条目 1 Stale；条目 2 保持 Active。
    index.handle(ContextEvent::FileWritten {
        path: "a.rs".to_string(),
    });
    // 先把条目 3 剪裁，验证已 Pruned 的条目再标记保持不变。
    index.mark_pruned(&index.entries_for_message(3));

    let revision = index.current_revision();
    index.mark_pruned(&[
        index.entries_for_message(1)[0],
        index.entries_for_message(2)[0],
        index.entries_for_message(3)[0],
    ]);

    assert_eq!(index.current_revision(), revision, "revision 不变");
    assert_eq!(
        index.entry(index.entries_for_message(1)[0]).unwrap().state,
        EntryState::Pruned
    );
    assert_eq!(
        index.entry(index.entries_for_message(2)[0]).unwrap().state,
        EntryState::Pruned
    );
    assert_eq!(
        index.entry(index.entries_for_message(3)[0]).unwrap().state,
        EntryState::Pruned
    );
}
