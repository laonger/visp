//! `ContextTrimmerAssembly` 装配与事件装箱测试。

use visp_config::PruningSection;
use visp_context::index::EntryState;

use super::*;

fn section(enabled: bool) -> PruningSection {
    PruningSection {
        enabled,
        safety_margin_tokens: 1_000,
        min_reclaim_tokens: 500,
    }
}

#[test]
fn enabled_true_assembles_pruning_trimmer() {
    let assembly = ContextTrimmerAssembly::from_section(&section(true));
    assert!(assembly.is_pruning(), "enabled=true 应装配 PruningTrimmer");
    assert!(assembly.index().is_some(), "剪裁开启时应创建索引");
    // 装配出的裁剪器可正常注入（trait object 可构造）。
    let _trimmer = assembly.trimmer();
}

#[test]
fn enabled_false_keeps_default_trimmer() {
    let assembly = ContextTrimmerAssembly::from_section(&section(false));
    assert!(
        !assembly.is_pruning(),
        "enabled=false 应保持 DefaultContextTrimmer"
    );
    assert!(assembly.index().is_none(), "剪裁关闭时不应创建索引");
    // 事件入口退化为空操作，不应 panic。
    assembly.record_tool_result(1, "read_file", r#"{"path":"a.rs"}"#, "body", false);
    assembly.record_file_written("a.rs");
    assembly.record_workspace_changed();
    let _trimmer = assembly.trimmer();
}

#[test]
fn tool_completed_creates_index_entry() {
    let assembly = ContextTrimmerAssembly::from_section(&section(true));
    assembly.record_tool_result(
        42,
        "read_file",
        r#"{"path":"src/a.rs"}"#,
        "file body",
        false,
    );

    let index = assembly.index().expect("索引应存在");
    let entries = index.entries();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.message_id, 42);
    assert_eq!(entry.tool_name, "read_file");
    assert_eq!(entry.state, EntryState::Active);
    assert!(entry.prunable);
}

#[test]
fn file_written_invalidates_read_entries() {
    let assembly = ContextTrimmerAssembly::from_section(&section(true));
    assembly.record_tool_result(1, "read_file", r#"{"path":"src/a.rs"}"#, "v1", false);
    let index = assembly.index().expect("索引应存在");
    assert!(index.path_version("src/a.rs").is_some());
    assert_eq!(index.current_revision().0, 0);

    // write_file 完成：ToolCompleted（写条目）+ FileWritten（读取条目失效）。
    assembly.record_tool_result(2, "write_file", r#"{"path":"src/a.rs"}"#, "ok", false);

    assert_eq!(index.current_revision().0, 1, "文件写入应递增 revision");
    assert!(
        index.path_version("src/a.rs").is_none(),
        "写入后路径版本应作废"
    );
    let read_entry = index
        .entries()
        .into_iter()
        .find(|entry| entry.message_id == 1)
        .expect("读取条目应存在");
    assert_eq!(read_entry.state, EntryState::Stale);
}

#[test]
fn failed_write_does_not_invalidate_read_entries() {
    let assembly = ContextTrimmerAssembly::from_section(&section(true));
    assembly.record_tool_result(1, "read_file", r#"{"path":"src/a.rs"}"#, "v1", false);

    // 写入失败：仍记录 ToolCompleted，但不应发出 FileWritten。
    assembly.record_tool_result(2, "write_file", r#"{"path":"src/a.rs"}"#, "denied", true);

    let index = assembly.index().expect("索引应存在");
    assert_eq!(index.current_revision().0, 0, "失败写不应递增 revision");
    let read_entry = index
        .entries()
        .into_iter()
        .find(|entry| entry.message_id == 1)
        .expect("读取条目应存在");
    assert_eq!(read_entry.state, EntryState::Active);
}

#[test]
fn workspace_changed_bumps_revision_and_stales_queries() {
    let assembly = ContextTrimmerAssembly::from_section(&section(true));
    assembly.record_tool_result(1, "grep", r#"{"pattern":"needle"}"#, "hit", false);
    let index = assembly.index().expect("索引应存在");
    assert_eq!(index.current_revision().0, 0);

    // bash 完成（无论成败）→ WorkspaceChanged。
    assembly.record_tool_result(2, "bash", r#"{"command":"cargo test"}"#, "failed", false);

    assert_eq!(index.current_revision().0, 1);
    let query_entry = index
        .entries()
        .into_iter()
        .find(|entry| entry.message_id == 1)
        .expect("查询条目应存在");
    assert_eq!(query_entry.state, EntryState::Stale);
}
