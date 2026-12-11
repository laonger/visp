use rusqlite::{Connection, OptionalExtension, Result, params};
use visp_core::compaction::CompactionCheckpoint;

/// `session_checkpoint` 表 DAO。
///
/// 写入一律走 UPSERT：同一 `(session_id, up_to_index)` 再次写入时覆盖摘要、
/// 指纹与 token 统计等字段，避免「锚点校验失败 → 重算」路径撞唯一约束。
pub struct CheckpointRepo;

const COLUMNS: &str = "id, session_id, up_to_index, summary, prev_checkpoint_id, \
                       boundary_fingerprint, input_tokens, output_tokens, provider, model, \
                       template_version, created_at, updated_at";

impl CheckpointRepo {
    /// 插入或覆盖一条 checkpoint，返回该行的自增 `id`。
    ///
    /// UPSERT 时保留原有 `id` 与 `created_at`，刷新其余字段；
    /// `created_at` / `updated_at` 传 0 时以当前时间填充。
    pub fn insert(conn: &Connection, cp: &CompactionCheckpoint) -> Result<i64> {
        let now = chrono::Utc::now().timestamp_millis();
        let created_at = if cp.created_at > 0 {
            cp.created_at
        } else {
            now
        };
        let updated_at = if cp.updated_at > 0 {
            cp.updated_at
        } else {
            now
        };
        let up_to_index = i64::try_from(cp.up_to_index).unwrap_or(i64::MAX);

        conn.query_row(
            "INSERT INTO session_checkpoint
                 (session_id, up_to_index, summary, prev_checkpoint_id, boundary_fingerprint,
                  input_tokens, output_tokens, provider, model, template_version,
                  created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(session_id, up_to_index) DO UPDATE SET
                 summary              = excluded.summary,
                 prev_checkpoint_id   = excluded.prev_checkpoint_id,
                 boundary_fingerprint = excluded.boundary_fingerprint,
                 input_tokens         = excluded.input_tokens,
                 output_tokens        = excluded.output_tokens,
                 provider             = excluded.provider,
                 model                = excluded.model,
                 template_version     = excluded.template_version,
                 updated_at           = excluded.updated_at
             RETURNING id",
            params![
                cp.session_id,
                up_to_index,
                cp.summary,
                cp.prev_checkpoint_id,
                cp.boundary_fingerprint,
                to_i64(cp.input_tokens),
                to_i64(cp.output_tokens),
                cp.provider,
                cp.model,
                cp.template_version,
                created_at,
                updated_at,
            ],
            |row| row.get(0),
        )
    }

    /// 该会话最新（`up_to_index` 最大）的 checkpoint。
    pub fn latest(conn: &Connection, session_id: &str) -> Result<Option<CompactionCheckpoint>> {
        conn.query_row(
            &format!(
                "SELECT {COLUMNS} FROM session_checkpoint
                 WHERE session_id = ?1
                 ORDER BY up_to_index DESC, id DESC
                 LIMIT 1"
            ),
            params![session_id],
            row_to_checkpoint,
        )
        .optional()
    }

    /// 按 `up_to_index` 升序列出该会话的全部 checkpoint。
    pub fn list(conn: &Connection, session_id: &str) -> Result<Vec<CompactionCheckpoint>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM session_checkpoint
             WHERE session_id = ?1
             ORDER BY up_to_index ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![session_id], row_to_checkpoint)?;
        rows.collect()
    }

    /// 该会话最新 checkpoint 的行 id（供写入时构造 `prev_checkpoint_id`）。
    pub fn latest_id(conn: &Connection, session_id: &str) -> Result<Option<i64>> {
        conn.query_row(
            "SELECT id FROM session_checkpoint WHERE session_id = ?1
             ORDER BY up_to_index DESC, id DESC LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
    }

    /// 删除该会话的全部 checkpoint（外键级联之外的显式清理入口）。
    pub fn delete_by_session(conn: &Connection, session_id: &str) -> Result<usize> {
        conn.execute(
            "DELETE FROM session_checkpoint WHERE session_id = ?1",
            params![session_id],
        )
    }
}

fn row_to_checkpoint(row: &rusqlite::Row) -> Result<CompactionCheckpoint> {
    let up_to_index: i64 = row.get(2)?;
    let input_tokens: i64 = row.get(6)?;
    let output_tokens: i64 = row.get(7)?;
    Ok(CompactionCheckpoint {
        session_id: row.get(1)?,
        up_to_index: usize::try_from(up_to_index).unwrap_or(0),
        summary: row.get(3)?,
        prev_checkpoint_id: row.get(4)?,
        boundary_fingerprint: row.get(5)?,
        input_tokens: u64::try_from(input_tokens).unwrap_or(0),
        output_tokens: u64::try_from(output_tokens).unwrap_or(0),
        provider: row.get(8)?,
        model: row.get(9)?,
        template_version: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "checkpoint_repo_tests.rs"]
mod tests;
