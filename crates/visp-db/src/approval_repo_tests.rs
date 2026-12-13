use super::*;
use crate::schema::Migrator;
use crate::session_repo::SessionRepo;
use std::collections::HashSet;
use visp_core::provider::LlmConfig;
use visp_core::session::{Session, SessionStatus};

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    Migrator::run(&conn).unwrap();
    conn
}

fn insert_session(conn: &Connection, id: &str) {
    let session = Session {
        id: id.to_string(),
        project_path: "/tmp".into(),
        status: SessionStatus::Idle,
        created_at: std::time::Instant::now(),
        created_at_unix: Some(1700000000000),
        history: vec![],
        last_user_message: None,
        config: LlmConfig::default(),
        system_prompt_template: "default".into(),
        approved_tools: HashSet::new(),
        agent_name: "default".into(),
        parent_id: None,
        parent_tool_call_id: None,
        permission: vec![],
    };
    SessionRepo::insert(conn, &session).unwrap();
}

fn record(session_id: &str, tool_name: &str, decision: ApprovalDecision) -> ApprovalRecord {
    ApprovalRecord {
        session_id: session_id.to_string(),
        tool_call_id: Some(format!("call_{tool_name}")),
        tool_name: tool_name.to_string(),
        decision,
        detail: None,
        created_at: 0,
    }
}

#[test]
fn test_insert_and_list_order() {
    let conn = setup();
    insert_session(&conn, "ses-ap-1");

    ApprovalDecisionRepo::insert(
        &conn,
        &record("ses-ap-1", "read_file", ApprovalDecision::Approve),
    )
    .unwrap();
    ApprovalDecisionRepo::insert(&conn, &record("ses-ap-1", "bash", ApprovalDecision::Deny))
        .unwrap();

    let records = ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-1").unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].tool_name, "read_file");
    assert_eq!(records[0].decision, ApprovalDecision::Approve);
    assert_eq!(records[1].tool_name, "bash");
    assert_eq!(records[1].decision, ApprovalDecision::Deny);
    // created_at 为 0 时由 repo 填充当前时间
    assert!(records[0].created_at > 0);
}

/// 同一 (session_id, tool_call_id) 重复落库 → upsert 覆盖，表内仅一条且为最新状态（P2-23）。
#[test]
fn duplicate_approval_upserts_instead_of_inserting() {
    let conn = setup();
    insert_session(&conn, "ses-ap-upsert");

    let mut first = record("ses-ap-upsert", "bash", ApprovalDecision::Approve);
    first.detail = Some("first".to_string());
    first.created_at = 1_000;
    ApprovalDecisionRepo::insert(&conn, &first).unwrap();

    let mut second = record("ses-ap-upsert", "bash", ApprovalDecision::Deny);
    second.detail = Some("second".to_string());
    second.created_at = 2_000;
    let id = ApprovalDecisionRepo::insert(&conn, &second).unwrap();

    let records = ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-upsert").unwrap();
    assert_eq!(records.len(), 1, "重复审批必须 upsert 而非新增行");
    assert_eq!(records[0].decision, ApprovalDecision::Deny);
    assert_eq!(records[0].detail.as_deref(), Some("second"));
    assert_eq!(records[0].created_at, 2_000);

    let row_id: i64 = conn
        .query_row(
            "SELECT id FROM approval_decision WHERE session_id = 'ses-ap-upsert'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(id, row_id, "upsert 应返回唯一行的 id");
}

#[test]
fn test_list_filters_by_session() {
    let conn = setup();
    insert_session(&conn, "ses-ap-2a");
    insert_session(&conn, "ses-ap-2b");

    ApprovalDecisionRepo::insert(
        &conn,
        &record("ses-ap-2a", "read_file", ApprovalDecision::AlwaysAllow),
    )
    .unwrap();
    ApprovalDecisionRepo::insert(&conn, &record("ses-ap-2b", "bash", ApprovalDecision::Deny))
        .unwrap();

    let records = ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-2a").unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].decision, ApprovalDecision::AlwaysAllow);
}

#[test]
fn test_delete_session_cascades_approvals() {
    let conn = setup();
    insert_session(&conn, "ses-ap-3");

    ApprovalDecisionRepo::insert(
        &conn,
        &record("ses-ap-3", "read_file", ApprovalDecision::Approve),
    )
    .unwrap();
    assert_eq!(
        ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-3")
            .unwrap()
            .len(),
        1
    );

    SessionRepo::delete(&conn, "ses-ap-3").unwrap();

    assert!(
        ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-3")
            .unwrap()
            .is_empty(),
        "删除 session 后审批记录应级联删除"
    );
}

#[test]
fn test_detail_null_roundtrip() {
    let conn = setup();
    insert_session(&conn, "ses-ap-4");

    let mut rec = record("ses-ap-4", "bash", ApprovalDecision::Deny);
    rec.detail = None;
    ApprovalDecisionRepo::insert(&conn, &rec).unwrap();

    let mut with_detail = record("ses-ap-4", "bash", ApprovalDecision::Deny);
    with_detail.tool_call_id = None;
    with_detail.detail = Some("timeout".to_string());
    ApprovalDecisionRepo::insert(&conn, &with_detail).unwrap();

    let records = ApprovalDecisionRepo::list_by_session(&conn, "ses-ap-4").unwrap();
    assert_eq!(records[0].detail, None);
    assert_eq!(records[0].tool_call_id, Some("call_bash".to_string()));
    assert_eq!(records[1].detail.as_deref(), Some("timeout"));
    assert_eq!(records[1].tool_call_id, None);
}
