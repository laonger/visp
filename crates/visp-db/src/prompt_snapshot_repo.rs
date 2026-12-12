use rusqlite::{Connection, OptionalExtension, Result, params};

/// A cached system-prompt snapshot row.
///
/// `id` / `created_at` / `updated_at` are populated when reading; they are
/// ignored when passed to [`PromptSnapshotRepo::upsert`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSnapshotRecord {
    pub id: i64,
    pub provider: String,
    pub model: String,
    pub cwd: String,
    /// 一次请求实际发送的 system 部分：`system_content` + tools JSON 拼接文本。
    pub prompt_text: String,
    pub hash: String,
    pub tokens: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl PromptSnapshotRecord {
    /// Build a record for insertion/update. Timestamps and id are left at 0.
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        cwd: impl Into<String>,
        prompt_text: impl Into<String>,
        hash: impl Into<String>,
        tokens: Option<i64>,
    ) -> Self {
        Self {
            id: 0,
            provider: provider.into(),
            model: model.into(),
            cwd: cwd.into(),
            prompt_text: prompt_text.into(),
            hash: hash.into(),
            tokens,
            created_at: 0,
            updated_at: 0,
        }
    }
}

/// Result of [`PromptSnapshotRepo::upsert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Inserted,
    Updated,
    Unchanged,
}

/// Prompt snapshot table DAO.
pub struct PromptSnapshotRepo;

impl PromptSnapshotRepo {
    /// Fetch the row for `(provider, model, cwd)`, if any.
    pub fn get_by_key(
        conn: &Connection,
        provider: &str,
        model: &str,
        cwd: &str,
    ) -> Result<Option<PromptSnapshotRecord>> {
        conn.query_row(
            "SELECT id, provider, model, cwd, prompt_text, hash, tokens, created_at, updated_at
             FROM prompt_snapshot WHERE provider = ?1 AND model = ?2 AND cwd = ?3",
            params![provider, model, cwd],
            |row| {
                Ok(PromptSnapshotRecord {
                    id: row.get(0)?,
                    provider: row.get(1)?,
                    model: row.get(2)?,
                    cwd: row.get(3)?,
                    prompt_text: row.get(4)?,
                    hash: row.get(5)?,
                    tokens: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            },
        )
        .optional()
    }

    /// Insert a new row, refresh it when the hash changed, or do nothing when
    /// the stored hash already matches.
    ///
    /// On insert `created_at` and `updated_at` are set to the current time.
    /// On update `prompt_text` / `hash` / `tokens` / `updated_at` are
    /// refreshed while `created_at` is preserved.
    pub fn upsert(conn: &Connection, record: &PromptSnapshotRecord) -> Result<UpsertOutcome> {
        if let Some(existing) =
            Self::get_by_key(conn, &record.provider, &record.model, &record.cwd)?
        {
            if existing.hash == record.hash {
                return Ok(UpsertOutcome::Unchanged);
            }
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "UPDATE prompt_snapshot SET prompt_text = ?1, hash = ?2, tokens = ?3, updated_at = ?4 WHERE id = ?5",
                params![
                    record.prompt_text,
                    record.hash,
                    record.tokens,
                    now,
                    existing.id
                ],
            )?;
            return Ok(UpsertOutcome::Updated);
        }

        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO prompt_snapshot (provider, model, cwd, prompt_text, hash, tokens, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                record.provider,
                record.model,
                record.cwd,
                record.prompt_text,
                record.hash,
                record.tokens,
                now,
            ],
        )?;
        Ok(UpsertOutcome::Inserted)
    }
}

#[cfg(test)]
#[path = "prompt_snapshot_repo_tests.rs"]
mod tests;
