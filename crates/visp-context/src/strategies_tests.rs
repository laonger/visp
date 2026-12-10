//! 剪裁策略测试。

use super::*;
use crate::index::{ContextEntry, ContextEvent, ContextIndex, EntryState, ResourceRef};

fn completed(message_id: u64, tool: &str, args: &str, output: &str) -> ContextEvent {
    ContextEvent::ToolCompleted {
        message_id,
        tool_name: tool.to_string(),
        arguments_json: args.to_string(),
        output: output.to_string(),
    }
}

/// 用索引快照构造扫描上下文并执行指定策略。
fn run(index: &ContextIndex, strategy: &dyn PruneStrategy) -> Vec<PruneCandidate> {
    let entries = index.entries();
    let ctx = PruneScanContext {
        entries: &entries,
        current_revision: index.current_revision(),
    };
    strategy.collect(&ctx)
}

fn all_strategies() -> [&'static dyn PruneStrategy; 3] {
    static STALE_FILE: StaleFilePruner = StaleFilePruner;
    static DUPLICATE: DuplicatePruner = DuplicatePruner;
    static QUERY_STALE: QueryStalePruner = QueryStalePruner;
    [&STALE_FILE, &DUPLICATE, &QUERY_STALE]
}

fn manual_entry(
    id: u64,
    state: EntryState,
    resource: Option<ResourceRef>,
    message_id: u64,
    prunable: bool,
) -> ContextEntry {
    ContextEntry {
        id: EntryId(id),
        state,
        resource,
        message_id,
        tool_name: "read_file".to_string(),
        created_revision: 0,
        last_write_revision: None,
        superseded_by: None,
        fingerprint: None,
        prunable,
    }
}

#[test]
fn stale_file_strategy_hits_stale_files_only() {
    let index = ContextIndex::new();
    index.handle(completed(
        1,
        "read_file",
        r#"{"path":"src/lib.rs"}"#,
        "old content",
    ));
    index.handle(ContextEvent::FileWritten {
        path: "src/lib.rs".to_string(),
    });

    let got = run(&index, &StaleFilePruner);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].message_id, 1);
    assert_eq!(got[0].reason, PruneReason::StaleFile);
    assert_eq!(got[0].priority, 1);
    assert_eq!(StaleFilePruner.name(), "stale_file");

    // 查询策略不应命中文件条目。
    assert!(run(&index, &QueryStalePruner).is_empty());
}

#[test]
fn duplicate_strategy_hits_superseded_queries_only() {
    let index = ContextIndex::new();
    // 同一 revision 内相同指纹的查询 → 第一条 Superseded。
    index.handle(completed(
        1,
        "grep",
        r#"{"pattern":"foo","path":"src"}"#,
        "hit",
    ));
    index.handle(completed(
        2,
        "grep",
        r#"{"pattern":"foo","path":"src"}"#,
        "hit",
    ));

    let got = run(&index, &DuplicatePruner);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].message_id, 1);
    assert_eq!(got[0].reason, PruneReason::Superseded);
    assert_eq!(got[0].priority, 2);
    assert_eq!(DuplicatePruner.name(), "duplicate");
}

#[test]
fn query_stale_strategy_hits_stale_queries_only() {
    let index = ContextIndex::new();
    index.handle(completed(1, "grep", r#"{"pattern":"foo"}"#, "hit"));
    index.handle(ContextEvent::WorkspaceChanged);

    let got = run(&index, &QueryStalePruner);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].message_id, 1);
    assert_eq!(got[0].reason, PruneReason::QueryStale);
    assert_eq!(got[0].priority, 3);
    assert_eq!(QueryStalePruner.name(), "query_stale");
}

#[test]
fn command_and_degraded_entries_never_matched() {
    let index = ContextIndex::new();
    // 命令条目：WorkspaceChanged 不会使其 Stale。
    index.handle(completed(1, "bash", r#"{"command":"cargo test"}"#, "ok"));
    // 参数解析失败 → 降级条目（resource=None，prunable=false）。
    index.handle(completed(2, "grep", r#"{}"#, "broken"));
    index.handle(ContextEvent::WorkspaceChanged);

    for strategy in all_strategies() {
        assert!(
            run(&index, strategy).is_empty(),
            "策略 {} 不应命中 Command/降级条目",
            strategy.name()
        );
    }
}

#[test]
fn prunable_false_entries_excluded() {
    let entry = manual_entry(
        1,
        EntryState::Stale,
        Some(ResourceRef::File {
            path: "src/lib.rs".to_string(),
            version_hash: 7,
            line_range: None,
        }),
        42,
        false,
    );
    let entries = vec![entry];
    let ctx = PruneScanContext {
        entries: &entries,
        current_revision: Revision(3),
    };
    assert!(StaleFilePruner.collect(&ctx).is_empty());
}

#[test]
fn merged_candidates_sorted_by_priority() {
    let entries = vec![
        manual_entry(
            1,
            EntryState::Stale,
            Some(ResourceRef::File {
                path: "src/a.rs".to_string(),
                version_hash: 1,
                line_range: None,
            }),
            10,
            true,
        ),
        manual_entry(
            2,
            EntryState::Superseded,
            Some(ResourceRef::Query {
                kind: "grep".to_string(),
                params_fingerprint: 2,
            }),
            11,
            true,
        ),
        manual_entry(
            3,
            EntryState::Stale,
            Some(ResourceRef::Query {
                kind: "glob".to_string(),
                params_fingerprint: 3,
            }),
            12,
            true,
        ),
    ];
    let ctx = PruneScanContext {
        entries: &entries,
        current_revision: Revision(1),
    };

    let mut candidates: Vec<PruneCandidate> = all_strategies()
        .iter()
        .flat_map(|strategy| strategy.collect(&ctx))
        .collect();
    candidates.sort_by_key(|c| c.priority);

    let priorities: Vec<u8> = candidates.iter().map(|c| c.priority).collect();
    assert_eq!(priorities, vec![1, 2, 3]);
    let messages: Vec<u64> = candidates.iter().map(|c| c.message_id).collect();
    assert_eq!(messages, vec![10, 11, 12]);
}

#[test]
fn empty_index_returns_empty() {
    let index = ContextIndex::new();
    for strategy in all_strategies() {
        assert!(run(&index, strategy).is_empty());
    }
}
