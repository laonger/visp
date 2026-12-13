use rusqlite::{Connection, Result};

/// Database schema version and migration logic.
pub struct Migrator;

impl Migrator {
    /// Current schema version (incremented on each migration).
    pub const VERSION: i64 = 10;

    /// SQL to create the session table.
    const CREATE_SESSION: &'static str = r#"
        CREATE TABLE IF NOT EXISTS session (
            id                TEXT PRIMARY KEY,
            project_path      TEXT NOT NULL,
            title             TEXT NOT NULL DEFAULT '',
            status            TEXT NOT NULL DEFAULT 'idle',
            model             TEXT NOT NULL DEFAULT '',
            system_prompt_template TEXT NOT NULL DEFAULT '',
            config_json       TEXT NOT NULL DEFAULT '{}',
            approved_tools    TEXT NOT NULL DEFAULT '[]',
            agent_name        TEXT NOT NULL DEFAULT 'default',
            parent_id         TEXT,
            parent_tool_call_id TEXT,
            permission_json   TEXT NOT NULL DEFAULT '[]',
            created_at        INTEGER NOT NULL,
            updated_at        INTEGER NOT NULL
        );
    "#;

    /// SQL to create the message table.
    const CREATE_MESSAGE: &'static str = r#"
        CREATE TABLE IF NOT EXISTS message (
            id                    INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id            TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
            role                  TEXT NOT NULL,
            type                  TEXT NOT NULL,
            content               TEXT NOT NULL DEFAULT '',
            tool_call_id          TEXT,
            tool_name             TEXT,
            tool_arguments        TEXT,
            tool_calls_json       TEXT,
            tool_result_is_error  INTEGER,
            tool_result_duration_ms INTEGER,
            tool_call_count       INTEGER NOT NULL DEFAULT 0,
            estimated_tokens      INTEGER NOT NULL DEFAULT 0,
            extra_blocks          TEXT,
            provider_metadata     TEXT,
            actual_tokens_input   INTEGER,
            actual_tokens_output  INTEGER,
            actual_cache_read     INTEGER,
            actual_cache_write    INTEGER,
            actual_cost           REAL,
            skip_context          INTEGER NOT NULL DEFAULT 0,
            images_json           TEXT,
            user_query_json       TEXT,
            created_at            INTEGER NOT NULL
        );
    "#;

    /// SQL to create the approval_decision audit table (v10).
    ///
    /// 审批决策独立于对话历史：不进入 prompt，也不影响 token 统计。
    const CREATE_APPROVAL_DECISION: &'static str = r#"
        CREATE TABLE IF NOT EXISTS approval_decision (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id   TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
            tool_call_id TEXT,
            tool_name    TEXT NOT NULL,
            decision     TEXT NOT NULL,          -- approve | deny | always_allow | interrupted
            detail       TEXT,                   -- 如 timeout / cancelled / 用户自定义输入
            created_at   INTEGER NOT NULL
        );
    "#;

    /// SQL to create the prompt_snapshot table (v7).
    const CREATE_PROMPT_SNAPSHOT: &'static str = r#"
        CREATE TABLE IF NOT EXISTS prompt_snapshot (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            provider    TEXT NOT NULL,
            model       TEXT NOT NULL,
            cwd         TEXT NOT NULL,
            prompt_text TEXT NOT NULL,
            hash        TEXT NOT NULL,
            tokens      INTEGER,
            created_at  INTEGER NOT NULL,
            updated_at  INTEGER NOT NULL,
            UNIQUE(provider, model, cwd)
        );
    "#;

    /// SQL to create the session_checkpoint table (v8).
    ///
    /// `prev_checkpoint_id` 是纯审计字段（链式引用），刻意不声明外键：
    /// 自引用外键在级联删除时会产生额外的删除顺序约束，而它不参与任何查询。
    const CREATE_SESSION_CHECKPOINT: &'static str = r#"
        CREATE TABLE IF NOT EXISTS session_checkpoint (
            id                   INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id           TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
            up_to_index          INTEGER NOT NULL,
            summary              TEXT NOT NULL,
            prev_checkpoint_id   INTEGER,
            boundary_fingerprint TEXT NOT NULL,
            input_tokens         INTEGER NOT NULL DEFAULT 0,
            output_tokens        INTEGER NOT NULL DEFAULT 0,
            provider             TEXT NOT NULL DEFAULT '',
            model                TEXT NOT NULL DEFAULT '',
            template_version     TEXT NOT NULL DEFAULT '',
            created_at           INTEGER NOT NULL,
            updated_at           INTEGER NOT NULL,
            UNIQUE(session_id, up_to_index)
        );
    "#;

    /// Indexes for performance.
    const INDEXES: &'static [&'static str] = &[
        "CREATE INDEX IF NOT EXISTS idx_message_session ON message(session_id, id);",
        "CREATE INDEX IF NOT EXISTS idx_message_session_role ON message(session_id, role);",
        "CREATE INDEX IF NOT EXISTS idx_message_tool_call ON message(tool_call_id);",
        "CREATE INDEX IF NOT EXISTS idx_session_project ON session(project_path, created_at);",
        "CREATE INDEX IF NOT EXISTS idx_session_updated ON session(updated_at);",
        "CREATE INDEX IF NOT EXISTS idx_session_parent_id ON session(parent_id);",
        "CREATE INDEX IF NOT EXISTS idx_checkpoint_session ON session_checkpoint(session_id, id);",
        "CREATE INDEX IF NOT EXISTS idx_approval_decision_session ON approval_decision(session_id, id);",
        // v10->v11: 同一工具调用只保留一条审批决策（P2-23）。
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_approval_decision_session_tool_call
             ON approval_decision(session_id, tool_call_id);",
    ];

    /// Run all pending migrations.
    /// Safe to call multiple times — uses PRAGMA user_version for idempotency.
    pub fn run(conn: &Connection) -> Result<()> {
        // PRAGMA configuration (must be outside transaction)
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -64000;",
        )?;

        // Schema changes in a single transaction
        conn.execute_batch("BEGIN TRANSACTION;")?;

        // Create tables
        conn.execute_batch(Self::CREATE_SESSION)?;
        conn.execute_batch(Self::CREATE_MESSAGE)?;

        // v6->v7: prompt snapshot cache table
        conn.execute_batch(Self::CREATE_PROMPT_SNAPSHOT)?;

        // v7->v8: compaction checkpoint table
        conn.execute_batch(Self::CREATE_SESSION_CHECKPOINT)?;

        // v9->v10: approval decision audit table
        conn.execute_batch(Self::CREATE_APPROVAL_DECISION)?;

        // Ensure all columns exist (idempotent via pragma_table_info checks).
        // Runs unconditionally — not gated on current_version — to self-heal
        // databases whose version was bumped ahead of the actual schema.

        // v1→v2: tool_calls_json
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_calls_json'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch("ALTER TABLE message ADD COLUMN tool_calls_json TEXT;")?;
            }
        }

        // 自愈：tool_name 列（tool 结果消息落库用；最早版本即存在，缺失时补列）
        {
            let has_column: bool = conn
                .prepare("SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_name'")
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch("ALTER TABLE message ADD COLUMN tool_name TEXT;")?;
            }
        }

        // v2→v3: skip_context
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='skip_context'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch(
                    "ALTER TABLE message ADD COLUMN skip_context INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
        }

        // v3→v4: tool_call_count (message table)
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='tool_call_count'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch(
                    "ALTER TABLE message ADD COLUMN tool_call_count INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
        }

        // v3→v4: multi-agent columns (session table)
        {
            for (col, def) in &[
                ("agent_name", "TEXT NOT NULL DEFAULT 'default'"),
                ("parent_id", "TEXT"),
                ("permission_json", "TEXT NOT NULL DEFAULT '[]'"),
            ] {
                let has_column: bool = conn
                    .prepare(&format!(
                        "SELECT COUNT(*) FROM pragma_table_info('session') WHERE name='{col}'"
                    ))
                    .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                    .map(|c| c > 0)
                    .unwrap_or(false);
                if !has_column {
                    conn.execute_batch(&format!("ALTER TABLE session ADD COLUMN {col} {def};"))?;
                }
            }
        }

        // v5->v6: images_json (message table) - persist image data for multimodal requests
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='images_json'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch("ALTER TABLE message ADD COLUMN images_json TEXT;")?;
            }
        }

        // v9->v10: user_query_json (message table) - 挂载 UserQuery 载荷，仅用于展示/重放
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('message') WHERE name='user_query_json'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch("ALTER TABLE message ADD COLUMN user_query_json TEXT;")?;
            }
        }

        // v8→v9: session.parent_tool_call_id（父消息 tool_call_id → 子 session 绑定）
        {
            let has_column: bool = conn
                .prepare(
                    "SELECT COUNT(*) FROM pragma_table_info('session') WHERE name='parent_tool_call_id'",
                )
                .and_then(|mut s| s.query_row([], |row| row.get::<_, i64>(0)))
                .map(|c| c > 0)
                .unwrap_or(false);
            if !has_column {
                conn.execute_batch("ALTER TABLE session ADD COLUMN parent_tool_call_id TEXT;")?;
            }
        }

        // v10→v11: approval_decision 唯一约束前清理存量重复行（P2-23）。
        // 同 (session_id, tool_call_id) 保留最新（id 最大）一条；tool_call_id 为
        // NULL 的行不参与去重——SQLite 的 UNIQUE 索引视每个 NULL 互不相等，
        // 这些行本就不会冲突。清理后建唯一索引，重复迁移时该语句自然为空操作。
        conn.execute_batch(
            "DELETE FROM approval_decision
             WHERE tool_call_id IS NOT NULL
               AND id NOT IN (
                   SELECT MAX(id) FROM approval_decision
                   WHERE tool_call_id IS NOT NULL
                   GROUP BY session_id, tool_call_id
               );",
        )?;

        // Create indexes (after all columns exist from version-specific migrations)
        for idx in Self::INDEXES {
            conn.execute_batch(idx)?;
        }

        // Update version
        conn.pragma_update(None, "user_version", Self::VERSION)?;

        conn.execute_batch("COMMIT;")?;

        Ok(())
    }
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
