//! Startup refresh of stored system prompt templates for existing sessions.
//!
//! See `docs/design/2026-12-13-system-prompt-template-refresh-design.md`.

use crate::session_repo::SessionRepo;
use rusqlite::{Connection, Result};
use std::path::Path;
use visp_config::prompt::load_system_prompt_template;

/// Summary of a startup template refresh pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshReport {
    /// Main sessions in the target project that were evaluated.
    pub scanned: usize,
    /// Sessions whose stored template was rewritten.
    pub refreshed: usize,
    /// Sessions evaluated but left untouched (base already current).
    pub skipped: usize,
}

/// Synchronize the stored system prompt template of existing main sessions in
/// `working_dir` with the template that would be loaded today.
///
/// Only top-level sessions (`parent_id IS NULL`) are touched: child sessions
/// carry an agent identity prefix appended exactly once at spawn time, so
/// overwriting their template would drop that prefix permanently.
///
/// A session is refreshed when its stored template is empty or no longer starts
/// with the currently loaded template; otherwise it is skipped (no write).
/// Per-session failures are logged and skipped; only a failure to list the
/// project's sessions is returned as `Err`.
pub fn refresh_system_prompt_templates(
    conn: &Connection,
    working_dir: &Path,
) -> Result<RefreshReport> {
    let project = working_dir.to_string_lossy();
    let sessions = SessionRepo::list_by_project(conn, &project)?;

    let mut report = RefreshReport {
        scanned: 0,
        refreshed: 0,
        skipped: 0,
    };

    for session in sessions.iter().filter(|s| s.parent_id.is_none()) {
        report.scanned += 1;

        let loaded = load_system_prompt_template(&session.project_path);
        let is_current = !session.system_prompt_template.is_empty()
            && session.system_prompt_template.starts_with(&loaded);

        if is_current {
            report.skipped += 1;
            continue;
        }

        match SessionRepo::update_system_prompt_template(conn, &session.id, &loaded) {
            Ok(_) => report.refreshed += 1,
            Err(error) => {
                tracing::warn!(
                    session_id = %session.id,
                    %error,
                    "failed to refresh system prompt template; continuing"
                );
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
#[path = "prompt_refresh_tests.rs"]
mod tests;
