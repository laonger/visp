use rusqlite::{Connection, Result, params};
use visp_core::approval::{ApprovalDecision, ApprovalRecord};

/// `approval_decision` 表 DAO（审批决策审计）。
///
/// 只追加、不更新：每条决策独立成行，按 `id` 升序即为决策发生顺序。
pub struct ApprovalDecisionRepo;

impl ApprovalDecisionRepo {
    /// 插入一条审批记录，返回自增 `id`。
    ///
    /// `created_at` 为 0 时以当前时间填充（与其他 repo 的约定一致）。
    pub fn insert(conn: &Connection, rec: &ApprovalRecord) -> Result<i64> {
        let now = if rec.created_at > 0 {
            rec.created_at
        } else {
            chrono::Utc::now().timestamp_millis()
        };
        conn.execute(
            "INSERT INTO approval_decision
                 (session_id, tool_call_id, tool_name, decision, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                rec.session_id,
                rec.tool_call_id,
                rec.tool_name,
                rec.decision.as_str(),
                rec.detail,
                now,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 按写入顺序（`id` 升序）列出该会话的全部审批记录。
    ///
    /// 遇到无法识别的 `decision` 取值时记录 WARN 并跳过该行，避免一行脏数据
    /// 让整次审计查询失败。
    pub fn list_by_session(conn: &Connection, session_id: &str) -> Result<Vec<ApprovalRecord>> {
        let mut stmt = conn.prepare(
            "SELECT session_id, tool_call_id, tool_name, decision, detail, created_at
             FROM approval_decision WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            let decision_str: String = row.get(3)?;
            match ApprovalDecision::from_str(&decision_str) {
                Some(decision) => Ok(Some(ApprovalRecord {
                    session_id: row.get(0)?,
                    tool_call_id: row.get(1)?,
                    tool_name: row.get(2)?,
                    decision,
                    detail: row.get(4)?,
                    created_at: row.get(5)?,
                })),
                None => {
                    tracing::warn!(
                        session_id = %session_id,
                        decision = %decision_str,
                        "未知的 approval_decision.decision 取值，跳过该行"
                    );
                    Ok(None)
                }
            }
        })?;

        let mut records = Vec::new();
        for row in rows {
            if let Some(record) = row? {
                records.push(record);
            }
        }
        Ok(records)
    }
}

#[cfg(test)]
#[path = "approval_repo_tests.rs"]
mod tests;
