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
