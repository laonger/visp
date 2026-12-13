use super::*;
use crate::schema::Migrator;
use crate::session_repo::SessionRepo;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use visp_config::prompt::{DEFAULT_SYSTEM_PROMPT, load_system_prompt_template};
use visp_core::provider::LlmConfig;
use visp_core::session::{Session, SessionStatus};

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();
    conn
}

fn session_with(id: &str, project_path: &Path, template: &str) -> Session {
    Session {
        id: id.to_string(),
        project_path: PathBuf::from(project_path),
        status: SessionStatus::Idle,
        created_at: std::time::Instant::now(),
        created_at_unix: Some(1700000000000),
        history: vec![],
        last_user_message: None,
        config: LlmConfig::default(),
        system_prompt_template: template.to_string(),
        approved_tools: HashSet::new(),
        agent_name: "default".into(),
        parent_id: None,
        parent_tool_call_id: None,
        permission: vec![],
    }
}

fn stored_template(conn: &Connection, id: &str) -> String {
    SessionRepo::get(conn, id)
        .unwrap()
        .unwrap()
        .system_prompt_template
}

fn write_project_prompt(dir: &Path, content: &str) {
    let visp_dir = dir.join(".visp");
    std::fs::create_dir_all(&visp_dir).unwrap();
    std::fs::write(visp_dir.join("system-prompt.md"), content).unwrap();
}

#[test]
fn test_stale_base_is_refreshed() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-stale");
    let loaded = load_system_prompt_template(dir);
    let stale = "OLD DEFAULT BASE\n\nsome agent appendix";
    assert!(!stale.starts_with(&loaded));

    SessionRepo::insert(&conn, &session_with("s1", dir, stale)).unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.refreshed, 1);
    assert_eq!(report.skipped, 0);
    assert_eq!(stored_template(&conn, "s1"), loaded);
}

#[test]
fn test_unchanged_base_with_appendix_is_skipped() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-skip");
    let loaded = load_system_prompt_template(dir);
    let template = format!("{loaded}\n\nappendix added per turn");
    assert!(template.starts_with(&loaded));

    SessionRepo::insert(&conn, &session_with("s2", dir, &template)).unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.refreshed, 0);
    assert_eq!(report.skipped, 1);
    assert_eq!(stored_template(&conn, "s2"), template);
}

#[test]
fn test_empty_template_is_refreshed() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-empty");
    let loaded = load_system_prompt_template(dir);

    SessionRepo::insert(&conn, &session_with("s3", dir, "")).unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.refreshed, 1);
    assert_eq!(stored_template(&conn, "s3"), loaded);
}

#[test]
fn test_child_session_is_not_refreshed() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-child");
    let stale = "You are agent \"x\" working on a project.\n\nOLD BASE";

    let mut child = session_with("child", dir, stale);
    child.parent_id = Some("parent".into());
    SessionRepo::insert(&conn, &child).unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.scanned, 0);
    assert_eq!(report.refreshed, 0);
    assert_eq!(stored_template(&conn, "child"), stale);
}

#[test]
fn test_other_project_path_is_ignored() {
    let conn = setup();
    let working_dir = Path::new("/proj/refresh-here");
    let other_dir = Path::new("/proj/refresh-elsewhere");
    let stale = "OLD BASE";

    SessionRepo::insert(&conn, &session_with("other", other_dir, stale)).unwrap();

    let report = refresh_system_prompt_templates(&conn, working_dir).unwrap();

    assert_eq!(report.scanned, 0);
    assert_eq!(report.refreshed, 0);
    assert_eq!(stored_template(&conn, "other"), stale);
}

#[test]
fn test_custom_file_modification_is_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write_project_prompt(dir, "CUSTOM V1");

    let conn = setup();
    // Session snapshot predates the file change.
    SessionRepo::insert(&conn, &session_with("s6", dir, "OLD\n\nappendix")).unwrap();

    // rewrite the project file
    write_project_prompt(dir, "CUSTOM V2");

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.refreshed, 1);
    assert_eq!(stored_template(&conn, "s6"), "CUSTOM V2");
}

#[test]
fn test_custom_file_deletion_falls_back_to_lower_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write_project_prompt(dir, "CUSTOM ONLY");

    let conn = setup();
    SessionRepo::insert(&conn, &session_with("s7", dir, "CUSTOM ONLY")).unwrap();

    std::fs::remove_file(dir.join(".visp").join("system-prompt.md")).unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();
    assert_eq!(report.refreshed, 1);

    let expected = load_system_prompt_template(dir);
    let got = stored_template(&conn, "s7");
    assert_eq!(got, expected);
    assert!(!got.contains("CUSTOM ONLY"));
}

#[test]
fn test_refresh_is_idempotent() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-idempotent");
    let stale = "OLD BASE";

    SessionRepo::insert(&conn, &session_with("s8", dir, stale)).unwrap();

    let first = refresh_system_prompt_templates(&conn, dir).unwrap();
    assert_eq!(first.refreshed, 1);

    let after_first = stored_template(&conn, "s8");
    let second = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(second.refreshed, 0);
    assert_eq!(second.skipped, 1);
    assert_eq!(stored_template(&conn, "s8"), after_first);
}

#[test]
fn test_report_counts_mixed_sessions() {
    let conn = setup();
    let dir = Path::new("/proj/refresh-stats");
    let loaded = load_system_prompt_template(dir);

    // Main session with stale base → refreshed.
    SessionRepo::insert(&conn, &session_with("main-stale", dir, "OLD BASE")).unwrap();
    // Main session with unchanged base + appendix → skipped.
    let unchanged = format!("{loaded}\n\nappendix");
    SessionRepo::insert(&conn, &session_with("main-ok", dir, &unchanged)).unwrap();
    // Child session in the same project → filtered out.
    let mut child = session_with("child", dir, "OLD BASE");
    child.parent_id = Some("main-ok".into());
    SessionRepo::insert(&conn, &child).unwrap();
    // Session in another project → not listed.
    SessionRepo::insert(
        &conn,
        &session_with("other", Path::new("/proj/refresh-stats-other"), "OLD BASE"),
    )
    .unwrap();

    let report = refresh_system_prompt_templates(&conn, dir).unwrap();

    assert_eq!(report.scanned, 2);
    assert_eq!(report.refreshed, 1);
    assert_eq!(report.skipped, 1);
    assert_eq!(stored_template(&conn, "main-stale"), loaded);
    assert_eq!(stored_template(&conn, "main-ok"), unchanged);
    assert_eq!(stored_template(&conn, "child"), "OLD BASE");
    assert_eq!(stored_template(&conn, "other"), "OLD BASE");
}

#[test]
fn test_default_fallback_matches_builtin() {
    // Sanity: when neither project nor a custom global file applies, the loaded
    // template is the built-in default. This anchors the fallback assertions above.
    let dir = Path::new("/proj/refresh-default-probe");
    let loaded = load_system_prompt_template(dir);
    if visp_config::path::system_prompt_global().map(|p| p.is_file()) != Some(true) {
        assert_eq!(loaded, DEFAULT_SYSTEM_PROMPT);
    }
}
