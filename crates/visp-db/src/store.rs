use std::sync::Mutex;

use rusqlite::OptionalExtension;
use visp_core::approval::{ApprovalDecisionStore, ApprovalRecord};
use visp_core::compaction::{CheckpointStore, CompactionCheckpoint};
use visp_core::error::SessionError;
use visp_core::message::Message;
use visp_core::session::{Session, SessionStore};

use crate::approval_repo::ApprovalDecisionRepo;
use crate::checkpoint_repo::CheckpointRepo;
use crate::message_repo::MessageRepo;
use crate::prompt_snapshot_repo::{PromptSnapshotRecord, PromptSnapshotRepo, UpsertOutcome};
use crate::schema::Migrator;
use crate::session_repo::SessionRepo;

/// SQLite-backed session store implementing `SessionStore` trait.
pub struct SqliteSessionStore {
    conn: Mutex<rusqlite::Connection>,
}

impl SqliteSessionStore {
    /// Open (or create) a SQLite database at the given path, run migrations.
    pub fn open(path: &str) -> Result<Self, SessionError> {
        let expanded = visp_config::path::expand_home(path);

        // Ensure parent directory exists
        if let Some(parent) = expanded.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SessionError::Other(format!("Failed to create db dir: {e}")))?;
        }

        let conn = rusqlite::Connection::open(&expanded)
            .map_err(|e| SessionError::Other(format!("Failed to open db: {e}")))?;

        // Set restrictive permissions on new DB file
        #[cfg(unix)]
        {
            use std::fs::set_permissions;
            use std::os::unix::fs::PermissionsExt;
            let _ = set_permissions(&expanded, std::fs::Permissions::from_mode(0o600));
        }

        // Run migration
        Migrator::run(&conn).map_err(|e| SessionError::Other(format!("Migration failed: {e}")))?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory database (for testing).
    pub fn open_in_memory() -> Result<Self, SessionError> {
        let conn = rusqlite::Connection::open_in_memory()
            .map_err(|e| SessionError::Other(format!("Failed to open in-memory db: {e}")))?;

        Migrator::run(&conn).map_err(|e| SessionError::Other(format!("Migration failed: {e}")))?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Insert or update the cached prompt snapshot for `(provider, model, cwd)`.
    pub fn upsert_prompt_snapshot(
        &self,
        record: &PromptSnapshotRecord,
    ) -> Result<UpsertOutcome, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        PromptSnapshotRepo::upsert(&conn, record)
            .map_err(|e| SessionError::Other(format!("Upsert prompt snapshot failed: {e}")))
    }

    /// Look up the cached prompt snapshot for `(provider, model, cwd)`.
    pub fn get_prompt_snapshot(
        &self,
        provider: &str,
        model: &str,
        cwd: &str,
    ) -> Result<Option<PromptSnapshotRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        PromptSnapshotRepo::get_by_key(&conn, provider, model, cwd)
            .map_err(|e| SessionError::Other(format!("Get prompt snapshot failed: {e}")))
    }

    /// Refresh the stored system prompt template of existing main sessions in
    /// `working_dir` to the template that would be loaded today.
    pub fn refresh_system_prompt_templates(
        &self,
        working_dir: &std::path::Path,
    ) -> Result<crate::prompt_refresh::RefreshReport, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        crate::prompt_refresh::refresh_system_prompt_templates(&conn, working_dir).map_err(|e| {
            SessionError::Other(format!("Refresh system prompt templates failed: {e}"))
        })
    }
}

impl CheckpointStore for SqliteSessionStore {
    fn latest_checkpoint(
        &self,
        session_id: &str,
    ) -> Result<Option<CompactionCheckpoint>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        CheckpointRepo::latest(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("Get latest checkpoint failed: {e}")))
    }

    fn insert_checkpoint(&self, cp: &CompactionCheckpoint) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        CheckpointRepo::insert(&conn, cp)
            .map(|_| ())
            .map_err(|e| SessionError::Other(format!("Insert checkpoint failed: {e}")))
    }

    fn list_checkpoints(
        &self,
        session_id: &str,
    ) -> Result<Vec<CompactionCheckpoint>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        CheckpointRepo::list(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("List checkpoints failed: {e}")))
    }
}

impl ApprovalDecisionStore for SqliteSessionStore {
    fn insert_approval(&self, rec: &ApprovalRecord) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        ApprovalDecisionRepo::insert(&conn, rec)
            .map(|_| ())
            .map_err(|e| SessionError::Other(format!("Insert approval decision failed: {e}")))
    }

    fn list_approvals(&self, session_id: &str) -> Result<Vec<ApprovalRecord>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        ApprovalDecisionRepo::list_by_session(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("List approval decisions failed: {e}")))
    }
}

impl SessionStore for SqliteSessionStore {
    fn create(&mut self, session: Session) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        SessionRepo::insert(&conn, &session).map_err(|e| {
            // Map UNIQUE constraint violation to AlreadyExists
            if let rusqlite::Error::SqliteFailure(err, _) = &e
                && err.code == rusqlite::ErrorCode::ConstraintViolation
            {
                return SessionError::AlreadyExists(session.id);
            }
            SessionError::Other(format!("Insert session failed: {e}"))
        })
    }

    fn get(&self, session_id: &str) -> Result<Session, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        let mut session = SessionRepo::get(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("Get session failed: {e}")))?
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))?;
        // Load messages from the message table to populate history
        session.history = MessageRepo::get_by_session(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("Get messages failed: {e}")))?;
        Ok(session)
    }

    fn list(&self) -> Result<Vec<Session>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        SessionRepo::list(&conn)
            .map_err(|e| SessionError::Other(format!("List sessions failed: {e}")))
    }

    fn delete(&mut self, session_id: &str) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        // Delete cascade handled by DB foreign key
        SessionRepo::delete(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("Delete session failed: {e}")))?;
        Ok(())
    }

    fn update(&mut self, session: Session) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        SessionRepo::update(&conn, &session)
            .map_err(|e| SessionError::Other(format!("Update session failed: {e}")))?;
        Ok(())
    }

    fn get_messages(&self, session_id: &str) -> Result<Vec<Message>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        MessageRepo::get_by_session(&conn, session_id)
            .map_err(|e| SessionError::Other(format!("Get messages failed: {e}")))
    }

    fn get_system_prompt(&self, session_id: &str) -> Result<String, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        conn.query_row(
            "SELECT system_prompt_template FROM session WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| SessionError::Other(format!("Get system prompt failed: {e}")))?
        .ok_or_else(|| SessionError::NotFound(session_id.to_string()))
    }

    fn append_message(&mut self, session_id: &str, message: Message) -> Result<(), SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        MessageRepo::insert(&conn, session_id, &message)
            .map_err(|e| SessionError::Other(format!("Append message failed: {e}")))?;
        Ok(())
    }

    fn list_by_project(&self, project_path: &str) -> Result<Vec<Session>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        SessionRepo::list_by_project(&conn, project_path)
            .map_err(|e| SessionError::Other(format!("List by project failed: {e}")))
    }

    fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<Session>, SessionError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| SessionError::Other(format!("Lock error: {e}")))?;
        let mut sessions = SessionRepo::list_child_sessions(&conn, parent_id)
            .map_err(|e| SessionError::Other(format!("List child sessions failed: {e}")))?;
        // Load history for each session (required by replay_session_history)
        for session in &mut sessions {
            session.history = MessageRepo::get_by_session(&conn, &session.id)
                .map_err(|e| SessionError::Other(format!("Get messages failed: {e}")))?;
        }
        Ok(sessions)
    }

    fn checkpoint_store(&self) -> Option<&dyn CheckpointStore> {
        // 同一 SQLite 连接同时承载 session 与 checkpoint，恢复时可直接读取。
        Some(self)
    }

    fn approval_store(&self) -> Option<&dyn ApprovalDecisionStore> {
        // 审批审计与 session 共用同一 SQLite 连接。
        Some(self)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
