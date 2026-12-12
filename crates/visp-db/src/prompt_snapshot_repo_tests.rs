use super::*;

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::schema::Migrator::run(&conn).unwrap();
    conn
}

fn record(hash: &str, text: &str) -> PromptSnapshotRecord {
    PromptSnapshotRecord::new(
        "anthropic",
        "claude-sonnet",
        "/proj/a",
        text,
        hash,
        Some(1234),
    )
}

#[test]
fn upsert_inserts_new() {
    let conn = setup();
    let outcome = PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();
    assert_eq!(outcome, UpsertOutcome::Inserted);

    let got = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .expect("record should exist");
    assert_eq!(got.id, 1);
    assert_eq!(got.prompt_text, "prompt one");
    assert_eq!(got.hash, "h1");
    assert_eq!(got.tokens, Some(1234));
    assert!(got.created_at > 0);
    assert_eq!(got.created_at, got.updated_at);
}

#[test]
fn upsert_noop_on_same_hash() {
    let conn = setup();
    PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();
    let before = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(5));
    let outcome = PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();
    assert_eq!(outcome, UpsertOutcome::Unchanged);

    let after = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.created_at, before.created_at);
}

#[test]
fn upsert_updates_on_hash_change() {
    let conn = setup();
    PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();
    let before = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(5));
    let outcome = PromptSnapshotRepo::upsert(&conn, &record("h2", "prompt two")).unwrap();
    assert_eq!(outcome, UpsertOutcome::Updated);

    let after = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.prompt_text, "prompt two");
    assert_eq!(after.hash, "h2");
    assert_eq!(after.created_at, before.created_at);
    assert!(after.updated_at > before.updated_at);
}

#[test]
fn upsert_refreshes_tokens_on_hash_change() {
    let conn = setup();
    PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();

    // Probe failed previously (tokens = NULL), now succeeds.
    let mut updated = record("h2", "prompt two");
    updated.tokens = None;
    PromptSnapshotRepo::upsert(&conn, &updated).unwrap();
    let after = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();
    assert_eq!(after.tokens, None);

    let mut backfilled = record("h3", "prompt three");
    backfilled.tokens = Some(5678);
    PromptSnapshotRepo::upsert(&conn, &backfilled).unwrap();
    let after = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();
    assert_eq!(after.tokens, Some(5678));
    assert_eq!(after.hash, "h3");
}

#[test]
fn get_by_key_hit_and_miss() {
    let conn = setup();
    PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();

    assert!(
        PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
            .unwrap()
            .is_some()
    );
    assert!(
        PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/other")
            .unwrap()
            .is_none()
    );
    assert!(
        PromptSnapshotRepo::get_by_key(&conn, "openai", "claude-sonnet", "/proj/a")
            .unwrap()
            .is_none()
    );
}

#[test]
fn store_roundtrip() {
    let store = crate::SqliteSessionStore::open_in_memory().unwrap();
    let rec = record("h1", "prompt one");
    assert_eq!(
        store.upsert_prompt_snapshot(&rec).unwrap(),
        UpsertOutcome::Inserted
    );

    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .expect("record should exist");
    assert_eq!(got.prompt_text, "prompt one");

    assert!(
        store
            .get_prompt_snapshot("anthropic", "claude-sonnet", "/missing")
            .unwrap()
            .is_none()
    );
}

#[test]
fn upsert_refreshes_prompt_text_on_hash_change() {
    let conn = setup();
    PromptSnapshotRepo::upsert(&conn, &record("h1", "prompt one")).unwrap();

    assert_eq!(
        PromptSnapshotRepo::upsert(&conn, &record("h2", "prompt two")).unwrap(),
        UpsertOutcome::Updated
    );
    let got = PromptSnapshotRepo::get_by_key(&conn, "anthropic", "claude-sonnet", "/proj/a")
        .unwrap()
        .unwrap();
    assert_eq!(got.prompt_text, "prompt two");
}
