use super::*;

fn setup_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();
    conn
}

#[test]
fn test_migrate_creates_tables() {
    let conn = setup_db();

    // Verify session table exists
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name IN ('session', 'message', 'prompt_snapshot', 'session_checkpoint') ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        tables,
        vec![
            "message",
            "prompt_snapshot",
            "session",
            "session_checkpoint"
        ]
    );
}

#[test]
fn test_migrate_creates_indexes() {
    let conn = setup_db();

    let indexes: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'idx_%' ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let expected: Vec<&str> = vec![
        "idx_approval_decision_session",
        "idx_approval_decision_session_tool_call",
        "idx_checkpoint_session",
        "idx_message_session",
        "idx_message_session_role",
        "idx_message_tool_call",
        "idx_session_parent_id",
        "idx_session_project",
        "idx_session_updated",
    ];
    assert_eq!(indexes, expected);
}

#[test]
fn test_migrate_idempotent() {
    let conn = setup_db();
    // Second run should not error
    Migrator::run(&conn).unwrap();
    // Verify still has the expected tables (ignore sqlite_* system tables)
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 5);
}

#[test]
fn test_migrate_parent_id_index_idempotent() {
    let conn = setup_db();
    // Verify the index exists after first migration
    let idx_count_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_session_parent_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(idx_count_before, 1);

    // Second migration run should be idempotent (IF NOT EXISTS)
    Migrator::run(&conn).unwrap();

    let idx_count_after: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_session_parent_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(idx_count_after, 1);
}

#[test]
fn test_migrate_version() {
    let conn = setup_db();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);
}

#[test]
fn test_migrate_v1_to_v2() {
    // Create a v1 database first (simulate schema without tool_calls_json)
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA cache_size = -64000;
         PRAGMA user_version = 1;
         CREATE TABLE IF NOT EXISTS session (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            model TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT '',
            config_json TEXT NOT NULL DEFAULT '{}',
            approved_tools TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS message (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            type TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            tool_call_id TEXT,
            tool_name TEXT,
            tool_arguments TEXT,
            tool_result_is_error INTEGER,
            tool_result_duration_ms INTEGER,
            estimated_tokens INTEGER NOT NULL DEFAULT 0,
            extra_blocks TEXT,
            provider_metadata TEXT,
            actual_tokens_input INTEGER,
            actual_tokens_output INTEGER,
            actual_cache_read INTEGER,
            actual_cache_write INTEGER,
            actual_cost REAL,
            created_at INTEGER NOT NULL
         );",
    )
    .unwrap();

    // Verify version is 1
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 1);

    // Run migration (should upgrade to v4)
    Migrator::run(&conn).unwrap();

    // Verify version is now 4 (migrates through v2→v3→v4 as well)
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);

    // Verify tool_calls_json column exists
    let has_column: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_calls_json'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(
        has_column,
        "tool_calls_json column should exist after migration"
    );
}

#[test]
fn test_migrate_v2_to_v3() {
    // Simulate a v2 database: message table WITH tool_calls_json but WITHOUT skip_context
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA cache_size = -64000;
         PRAGMA user_version = 2;
         CREATE TABLE IF NOT EXISTS session (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            model TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT '',
            config_json TEXT NOT NULL DEFAULT '{}',
            approved_tools TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS message (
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
            estimated_tokens INTEGER NOT NULL DEFAULT 0,
            extra_blocks TEXT,
            provider_metadata TEXT,
            actual_tokens_input INTEGER,
            actual_tokens_output INTEGER,
            actual_cache_read INTEGER,
            actual_cache_write INTEGER,
            actual_cost REAL,
            created_at INTEGER NOT NULL
         );",
    )
    .unwrap();

    // Verify version is 2
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);

    // Verify skip_context column does NOT exist yet
    let has_column_before: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='skip_context'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(
        !has_column_before,
        "skip_context should not exist before migration"
    );

    // Insert a session and a row with raw SQL to verify default value after migration
    conn.execute(
        "INSERT INTO session (id, project_path, created_at, updated_at)
         VALUES ('test-session', '/tmp', 1700000000000, 1700000000000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message (session_id, role, type, content, created_at)
         VALUES ('test-session', 'user', 'user', 'test content', 1700000000000)",
        [],
    )
    .unwrap();

    // Run migration (should upgrade to v3→v4)
    Migrator::run(&conn).unwrap();

    // Verify version is now 5
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);

    // Verify skip_context column exists
    let has_column: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='skip_context'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(
        has_column,
        "skip_context column should exist after migration"
    );

    // Verify existing data has skip_context = 0 (default)
    let skip_val: i64 = conn
        .query_row(
            "SELECT skip_context FROM message WHERE session_id = 'test-session'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(skip_val, 0, "existing rows should default to 0");
}

#[test]
fn test_migrate_v3_to_v4() {
    let conn = Connection::open_in_memory().unwrap();

    // Start at V3 by running migration then downgrading version
    Migrator::run(&conn).unwrap();
    conn.pragma_update(None, "user_version", 3i64).unwrap();

    // Insert a test row without the new columns (V3 schema)
    conn.execute(
        "INSERT INTO session (id, project_path, created_at, updated_at)
         VALUES ('test-session-v3', '/tmp', 1700000000000, 1700000000000)",
        [],
    )
    .unwrap();

    // Run migration again (should upgrade to V4)
    Migrator::run(&conn).unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);

    // Verify new columns exist
    for col in &["agent_name", "parent_id", "permission_json"] {
        let has_column: bool = conn
            .prepare(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('session') WHERE name='{col}'"
            ))
            .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
            .map(|c| c > 0)
            .unwrap_or(false);
        assert!(has_column, "{col} column should exist after V4 migration");
    }

    // Verify existing data has defaults
    let agent_name: String = conn
        .query_row(
            "SELECT agent_name FROM session WHERE id = 'test-session-v3'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        agent_name, "default",
        "existing rows should default to 'default'"
    );

    let parent_id: Option<String> = conn
        .query_row(
            "SELECT parent_id FROM session WHERE id = 'test-session-v3'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        parent_id.is_none(),
        "existing rows should have NULL parent_id"
    );

    let permission_json: String = conn
        .query_row(
            "SELECT permission_json FROM session WHERE id = 'test-session-v3'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        permission_json, "[]",
        "existing rows should default to '[]'"
    );
}

#[test]
fn test_migrate_pragma() {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();

    // journal_mode should be WAL (in-memory may differ, so just check no error)
    let _journal_mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    // In-memory databases may not support WAL, so just verify it ran
    // synchronous
    let sync: i64 = conn
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    assert_eq!(sync, 1); // NORMAL = 1

    // foreign_keys
    let fk: bool = conn
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap();
    assert!(fk);
}

#[test]
fn test_migrate_self_heals_when_version_exceeds_schema() {
    // Regression: a DB whose user_version already equals VERSION but whose
    // message table is missing the tool_call_count column (e.g. version
    // was bumped by a prior partial run). The migrator must repair the
    // schema instead of skipping.
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 4;
         CREATE TABLE IF NOT EXISTS session (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            model TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT '',
            config_json TEXT NOT NULL DEFAULT '{}',
            approved_tools TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS message (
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
            estimated_tokens INTEGER NOT NULL DEFAULT 0,
            extra_blocks TEXT,
            provider_metadata TEXT,
            actual_tokens_input INTEGER,
            actual_tokens_output INTEGER,
            actual_cache_read INTEGER,
            actual_cache_write INTEGER,
            actual_cost REAL,
            skip_context INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_message_session ON message(session_id, id);
         CREATE INDEX IF NOT EXISTS idx_message_session_role ON message(session_id, role);
         CREATE INDEX IF NOT EXISTS idx_message_tool_call ON message(tool_call_id);
         CREATE INDEX IF NOT EXISTS idx_session_project ON session(project_path, created_at);
         CREATE INDEX IF NOT EXISTS idx_session_updated ON session(updated_at);",
    )
    .unwrap();

    // Before migration: tool_call_count column is missing
    let has_before: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_call_count'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(
        !has_before,
        "tool_call_count should be missing before self-heal"
    );

    // Run migration — with the old code this early-returns because
    // user_version (4) >= VERSION (4), leaving the column missing.
    Migrator::run(&conn).unwrap();

    // After migration: tool_call_count column exists (self-healed)
    let has_after: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_call_count'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(has_after, "tool_call_count should be added by self-heal");
}

fn create_v6_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA user_version = 6;
         CREATE TABLE IF NOT EXISTS session (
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
         CREATE TABLE IF NOT EXISTS message (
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
         INSERT INTO session (id, project_path, created_at, updated_at)
         VALUES ('v6-session', '/proj/v6', 1700000000000, 1700000000000);
         INSERT INTO message (session_id, role, type, content, created_at)
         VALUES ('v6-session', 'user', 'text', 'hello v6', 1700000000001);
         INSERT INTO message (session_id, role, type, content, created_at)
         VALUES ('v6-session', 'assistant', 'text', 'hi from v6', 1700000000002);",
    )
    .unwrap();
    conn
}

#[test]
fn migration_creates_prompt_snapshot() {
    let conn = setup_db();

    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('prompt_snapshot') ORDER BY cid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        columns,
        vec![
            "id",
            "provider",
            "model",
            "cwd",
            "prompt_text",
            "hash",
            "tokens",
            "created_at",
            "updated_at",
        ]
    );

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);
}

#[test]
fn migration_creates_session_checkpoint() {
    let conn = setup_db();

    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('session_checkpoint') ORDER BY cid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        columns,
        vec![
            "id",
            "session_id",
            "up_to_index",
            "summary",
            "prev_checkpoint_id",
            "boundary_fingerprint",
            "input_tokens",
            "output_tokens",
            "provider",
            "model",
            "template_version",
            "created_at",
            "updated_at",
        ]
    );

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);
}

#[test]
fn migration_tolerates_leftover_snapshot_text_column() {
    // 曾短暂引入 v9 的 `snapshot_text` 列；库里残留该列不应妨碍读写，
    // 版本号回落到当前 VERSION，旧行内容保持不变。
    let conn = setup_db();
    conn.execute_batch(
        "ALTER TABLE prompt_snapshot ADD COLUMN snapshot_text TEXT NOT NULL DEFAULT '';
         PRAGMA user_version = 9;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO prompt_snapshot (provider, model, cwd, prompt_text, hash, created_at, updated_at)
         VALUES ('anthropic', 'claude', '/proj', 'old prompt', 'h1', 1, 1)",
        [],
    )
    .unwrap();

    Migrator::run(&conn).unwrap();

    conn.execute(
        "INSERT INTO prompt_snapshot (provider, model, cwd, prompt_text, hash, created_at, updated_at)
         VALUES ('anthropic', 'claude-2', '/proj', 'new prompt', 'h2', 2, 2)",
        [],
    )
    .unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);

    let (prompt_text, defaulted): (String, String) = conn
        .query_row(
            "SELECT prompt_text, snapshot_text FROM prompt_snapshot WHERE model = 'claude'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(prompt_text, "old prompt");
    assert_eq!(defaulted, "");
}

#[test]
fn migration_preserves_v6_data() {
    let conn = create_v6_db();
    Migrator::run(&conn).unwrap();

    let session_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM session", [], |row| row.get(0))
        .unwrap();
    assert_eq!(session_count, 1);

    let messages: Vec<String> = conn
        .prepare("SELECT content FROM message WHERE session_id = 'v6-session' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(messages, vec!["hello v6", "hi from v6"]);

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);
}

#[test]
fn migration_idempotent() {
    let conn = setup_db();
    Migrator::run(&conn).unwrap();
    Migrator::run(&conn).unwrap();

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='prompt_snapshot'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn migration_v9_adds_parent_tool_call_id_column() {
    let conn = setup_db();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('session') WHERE name='parent_tool_call_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1, "v9 应新增 session.parent_tool_call_id 列");

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);
}

#[test]
fn migration_v8_database_upgrades_to_v9() {
    // 模拟 v8 旧库：建表后去掉新列，user_version 置 8，再跑迁移应补齐。
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE session (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            model TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT 'default',
            config_json TEXT NOT NULL DEFAULT '{}',
            approved_tools TEXT NOT NULL DEFAULT '[]',
            agent_name TEXT NOT NULL DEFAULT 'default',
            parent_id TEXT,
            permission_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        PRAGMA user_version = 8;",
    )
    .unwrap();

    Migrator::run(&conn).unwrap();

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('session') WHERE name='parent_tool_call_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn unique_key_constraint() {
    let conn = setup_db();
    let insert = |text: &str| {
        conn.execute(
            "INSERT INTO prompt_snapshot (provider, model, cwd, prompt_text, hash, tokens, created_at, updated_at)
             VALUES ('anthropic', 'claude', '/proj', ?1, 'hash', 10, 1, 1)",
            rusqlite::params![text],
        )
    };

    insert("first").unwrap();
    let err = insert("second").unwrap_err();
    match err {
        rusqlite::Error::SqliteFailure(e, _) => {
            assert_eq!(e.code, rusqlite::ErrorCode::ConstraintViolation);
        }
        other => panic!("expected constraint violation, got {other:?}"),
    }
}

#[test]
fn test_migrate_v9_to_v10_adds_user_query_and_approval() {
    // 模拟 v9 库：尚无 user_query_json 列与 approval_decision 表。
    let conn = setup_db();
    conn.execute_batch(
        "DROP TABLE approval_decision;
         ALTER TABLE message DROP COLUMN user_query_json;
         PRAGMA user_version = 9;",
    )
    .unwrap();

    let has_column_before: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='user_query_json'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(!has_column_before, "user_query_json 在迁移前不应存在");

    Migrator::run(&conn).unwrap();

    // 新列与审计表均补齐
    let has_column_after: bool = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='user_query_json'")
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(has_column_after, "迁移后 user_query_json 列应存在");

    let has_table: bool = conn
        .prepare(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='approval_decision'",
        )
        .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
        .map(|c| c > 0)
        .unwrap_or(false);
    assert!(has_table, "迁移后 approval_decision 表应存在");

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, Migrator::VERSION);

    // 重复迁移不报错（幂等）
    Migrator::run(&conn).unwrap();
}

#[test]
fn migration_dedupes_existing_duplicates() {
    // 模拟 v10 库：approval_decision 尚无唯一索引，且存在存量重复行。
    let conn = setup_db();
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_approval_decision_session_tool_call;
         PRAGMA user_version = 10;
         INSERT INTO session (id, project_path, created_at, updated_at)
             VALUES ('mig-sess', '/tmp', 0, 0);
         INSERT INTO approval_decision
             (session_id, tool_call_id, tool_name, decision, detail, created_at)
         VALUES
             ('mig-sess', 'call-1', 'bash', 'approve', 'old', 1000),
             ('mig-sess', 'call-1', 'bash', 'deny', 'new', 2000),
             ('mig-sess', 'call-2', 'read_file', 'always_allow', NULL, 3000);",
    )
    .unwrap();

    Migrator::run(&conn).unwrap();

    // 每组 (session_id, tool_call_id) 仅保留最新（id 最大）一条。
    let rows: Vec<(String, String, i64)> = conn
        .prepare(
            "SELECT tool_call_id, decision, created_at
             FROM approval_decision ORDER BY id ASC",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("call-1".to_string(), "deny".to_string(), 2000),
            ("call-2".to_string(), "always_allow".to_string(), 3000),
        ],
        "迁移应清除存量重复行并保留每组最新一条"
    );

    // 唯一索引已建立。
    let idx_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type='index' AND name='idx_approval_decision_session_tool_call'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        idx_count, 1,
        "迁移应建立 (session_id, tool_call_id) 唯一索引"
    );

    // 重复迁移幂等。
    Migrator::run(&conn).unwrap();
}
