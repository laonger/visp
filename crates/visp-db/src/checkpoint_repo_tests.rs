use super::*;
use visp_core::compaction::{CheckpointStore, CompactionCheckpoint};
use visp_core::session::SessionStore;

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::schema::Migrator::run(&conn).unwrap();
    conn
}

fn insert_session(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO session (id, project_path, created_at, updated_at)
         VALUES (?1, '/proj/a', 1700000000000, 1700000000000)",
        params![id],
    )
    .unwrap();
}

fn checkpoint(session_id: &str, up_to_index: usize, summary: &str) -> CompactionCheckpoint {
    CompactionCheckpoint {
        session_id: session_id.to_string(),
        up_to_index,
        summary: summary.to_string(),
        prev_checkpoint_id: None,
        boundary_fingerprint: format!("fp-{up_to_index}"),
        input_tokens: 1000 + up_to_index as u64,
        output_tokens: 200 + up_to_index as u64,
        provider: "anthropic".to_string(),
        model: "claude-sonnet".to_string(),
        template_version: "v1".to_string(),
        created_at: 1700000001000 + up_to_index as i64,
        updated_at: 1700000002000 + up_to_index as i64,
    }
}

// ── 1: migrate_v7_to_v8 ──

#[test]
fn migrate_v7_to_v8() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v7.db");
    let conn = Connection::open(&path).unwrap();

    // Simulate a v7 database: session / message / prompt_snapshot exist,
    // session_checkpoint does not.
    conn.execute_batch(
        "PRAGMA user_version = 7;
         CREATE TABLE session (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            model TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT '',
            config_json TEXT NOT NULL DEFAULT '{}',
            approved_tools TEXT NOT NULL DEFAULT '[]',
            agent_name TEXT NOT NULL DEFAULT 'default',
            parent_id TEXT,
            permission_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE message (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            type TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            tool_call_id TEXT,
            tool_name TEXT,
            tool_arguments TEXT,
            tool_calls_json TEXT,
            tool_result_is_error INTEGER,
            tool_result_duration_ms INTEGER,
            tool_call_count INTEGER NOT NULL DEFAULT 0,
            estimated_tokens INTEGER NOT NULL DEFAULT 0,
            extra_blocks TEXT,
            provider_metadata TEXT,
            actual_tokens_input INTEGER,
            actual_tokens_output INTEGER,
            actual_cache_read INTEGER,
            actual_cache_write INTEGER,
            actual_cost REAL,
            skip_context INTEGER NOT NULL DEFAULT 0,
            images_json TEXT,
            created_at INTEGER NOT NULL
         );
         CREATE TABLE prompt_snapshot (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            cwd TEXT NOT NULL,
            prompt_text TEXT NOT NULL,
            hash TEXT NOT NULL,
            tokens INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            UNIQUE(provider, model, cwd)
         );",
    )
    .unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 7);

    crate::schema::Migrator::run(&conn).unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, crate::schema::Migrator::VERSION);

    let table_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_checkpoint'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table_count, 1);

    let index_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_checkpoint_session'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(index_count, 1);
}

// ── 2: migrate_idempotent ──

#[test]
fn migrate_idempotent() {
    let conn = setup();
    insert_session(&conn, "s1");
    CheckpointRepo::insert(&conn, &checkpoint("s1", 2, "summary one")).unwrap();

    crate::schema::Migrator::run(&conn).unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, crate::schema::Migrator::VERSION);

    // Existing checkpoint rows survive a re-run.
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM session_checkpoint", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 1);
}

// ── 3: insert_then_latest ──

#[test]
fn insert_then_latest() {
    let conn = setup();
    insert_session(&conn, "s1");

    let mut cp = checkpoint("s1", 3, "## summary\nbody");
    cp.prev_checkpoint_id = Some(7);
    let id = CheckpointRepo::insert(&conn, &cp).unwrap();
    assert!(id > 0);

    let got = CheckpointRepo::latest(&conn, "s1")
        .unwrap()
        .expect("checkpoint should exist");
    let mut expected = cp.clone();
    // `input_tokens` / `output_tokens` are stored as INTEGER; values round-trip.
    expected.session_id = "s1".to_string();
    assert_eq!(got, expected);

    assert!(CheckpointRepo::latest(&conn, "missing").unwrap().is_none());
}

// ── 4: upsert_same_boundary ──

#[test]
fn upsert_same_boundary() {
    let conn = setup();
    insert_session(&conn, "s1");

    let first = checkpoint("s1", 4, "first summary");
    let first_id = CheckpointRepo::insert(&conn, &first).unwrap();

    std::thread::sleep(std::time::Duration::from_millis(5));

    let mut second = checkpoint("s1", 4, "second summary");
    second.prev_checkpoint_id = Some(first_id);
    second.boundary_fingerprint = "fp-recomputed".to_string();
    second.updated_at = 1700000009000;
    let second_id = CheckpointRepo::insert(&conn, &second).unwrap();

    assert_eq!(second_id, first_id, "upsert must keep the original row id");

    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM session_checkpoint", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 1);

    let got = CheckpointRepo::latest(&conn, "s1").unwrap().unwrap();
    assert_eq!(got.summary, "second summary");
    assert_eq!(got.prev_checkpoint_id, Some(first_id));
    assert_eq!(got.boundary_fingerprint, "fp-recomputed");
    assert_eq!(got.updated_at, 1700000009000);
    // created_at of the original row is preserved.
    assert_eq!(got.created_at, first.created_at);
}

// ── 5: two_boundaries_latest_wins ──

#[test]
fn two_boundaries_latest_wins() {
    let conn = setup();
    insert_session(&conn, "s1");

    CheckpointRepo::insert(&conn, &checkpoint("s1", 2, "early")).unwrap();
    let later_id = CheckpointRepo::insert(&conn, &checkpoint("s1", 8, "late")).unwrap();

    let got = CheckpointRepo::latest(&conn, "s1").unwrap().unwrap();
    assert_eq!(got.up_to_index, 8);
    assert_eq!(got.summary, "late");
    assert_eq!(
        CheckpointRepo::latest_id(&conn, "s1").unwrap(),
        Some(later_id)
    );
}

// ── 6: list_ordered ──

#[test]
fn list_ordered() {
    let conn = setup();
    insert_session(&conn, "s1");

    for (cut, text) in [(8usize, "c"), (2, "a"), (5, "b")] {
        CheckpointRepo::insert(&conn, &checkpoint("s1", cut, text)).unwrap();
    }

    let cuts: Vec<usize> = CheckpointRepo::list(&conn, "s1")
        .unwrap()
        .iter()
        .map(|cp| cp.up_to_index)
        .collect();
    assert_eq!(cuts, vec![2, 5, 8]);
    assert!(CheckpointRepo::list(&conn, "missing").unwrap().is_empty());
}

// ── 7: session_delete_cascades ──

#[test]
fn session_delete_cascades() {
    let conn = setup();
    insert_session(&conn, "s1");
    insert_session(&conn, "s2");
    CheckpointRepo::insert(&conn, &checkpoint("s1", 2, "gone")).unwrap();
    CheckpointRepo::insert(&conn, &checkpoint("s2", 2, "kept")).unwrap();

    crate::session_repo::SessionRepo::delete(&conn, "s1").unwrap();

    assert!(CheckpointRepo::list(&conn, "s1").unwrap().is_empty());
    assert_eq!(CheckpointRepo::list(&conn, "s2").unwrap().len(), 1);

    // The FK cascade on its own also removes rows when foreign_keys is on.
    conn.execute("PRAGMA foreign_keys = ON", []).unwrap();
    conn.execute("DELETE FROM session WHERE id = 's2'", [])
        .unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM session_checkpoint", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
}

// ── 8: cross_session_isolation ──

#[test]
fn cross_session_isolation() {
    let conn = setup();
    insert_session(&conn, "s1");
    insert_session(&conn, "s2");

    CheckpointRepo::insert(&conn, &checkpoint("s1", 6, "s1 summary")).unwrap();
    CheckpointRepo::insert(&conn, &checkpoint("s2", 3, "s2 summary")).unwrap();

    let latest1 = CheckpointRepo::latest(&conn, "s1").unwrap().unwrap();
    assert_eq!(latest1.session_id, "s1");
    assert_eq!(latest1.up_to_index, 6);
    assert_eq!(latest1.summary, "s1 summary");

    let latest2 = CheckpointRepo::latest(&conn, "s2").unwrap().unwrap();
    assert_eq!(latest2.session_id, "s2");
    assert_eq!(latest2.up_to_index, 3);

    assert_eq!(CheckpointRepo::list(&conn, "s1").unwrap().len(), 1);
    assert_eq!(CheckpointRepo::list(&conn, "s2").unwrap().len(), 1);
}

// ── store round-trip (CheckpointStore impl) ──

#[test]
fn store_implements_checkpoint_store() {
    let mut store = crate::SqliteSessionStore::open_in_memory().unwrap();
    store.create(session("s1")).unwrap();

    let cp = checkpoint("s1", 5, "via store");
    store.insert_checkpoint(&cp).unwrap();

    let _: &dyn CheckpointStore = &store;
    assert_eq!(store.latest_checkpoint("s1").unwrap().as_ref(), Some(&cp));
    assert_eq!(store.list_checkpoints("s1").unwrap(), vec![cp]);
    assert!(store.latest_checkpoint("missing").unwrap().is_none());
}

fn session(id: &str) -> visp_core::session::Session {
    visp_core::session::Session {
        id: id.to_string(),
        project_path: "/tmp".into(),
        status: visp_core::session::SessionStatus::Idle,
        created_at: std::time::Instant::now(),
        created_at_unix: Some(1700000000000),
        history: vec![],
        last_user_message: None,
        config: visp_core::provider::LlmConfig::default(),
        system_prompt_template: "default".into(),
        approved_tools: std::collections::HashSet::new(),
        agent_name: "default".into(),
        parent_id: None,
        parent_tool_call_id: None,
        permission: vec![],
    }
}
