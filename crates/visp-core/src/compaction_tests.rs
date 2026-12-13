use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::agent::{AgentKind, AgentLoopContext};
use crate::compaction::{
    CheckpointStore, CompactionCheckpoint, CompactionPolicy, InTurnPolicy, SUMMARY_PREFIX,
    TurnFoldState, boundary_fingerprint, summary_pseudo_message,
};
use crate::context::NoopTrimmer;
use crate::error::SessionError;
use crate::message::{Message, Role};
use crate::provider::LlmConfig;

/// 构造一条带运行时序号的测试消息。
fn msg(role: Role, content: &str, message_id: u64) -> Message {
    let mut m = Message {
        role: role.clone(),
        kind: match role {
            Role::User => crate::message::MessageType::User,
            Role::Assistant => crate::message::MessageType::Text,
            Role::Tool => crate::message::MessageType::ToolResult,
            Role::System => crate::message::MessageType::System,
        },
        message_id,
        content: content.to_string(),
        ..Message::user(content)
    };
    // Message::user 已按内容估算 token，构造后保持字段一致即可。
    m.message_id = message_id;
    m
}

fn history() -> Vec<Message> {
    vec![
        msg(Role::System, "system prompt", 1),
        msg(Role::User, "hello", 2),
        msg(Role::Assistant, "hi there", 3),
        msg(Role::User, "do something", 4),
        msg(Role::Assistant, "done", 5),
    ]
}

fn checkpoint(session_id: &str, up_to_index: usize, summary: &str) -> CompactionCheckpoint {
    CompactionCheckpoint {
        session_id: session_id.to_string(),
        up_to_index,
        summary: summary.to_string(),
        prev_checkpoint_id: None,
        boundary_fingerprint: "deadbeefdeadbeef".to_string(),
        input_tokens: 100,
        output_tokens: 20,
        provider: "test-provider".to_string(),
        model: "test-model".to_string(),
        template_version: "builtin-v1".to_string(),
        created_at: 1_000,
        updated_at: 1_000,
    }
}

// ── 1a: 边界指纹 ──

#[test]
fn fingerprint_is_stable() {
    let h = history();
    let first = boundary_fingerprint(&h, 3);
    let second = boundary_fingerprint(&h, 3);
    assert!(first.is_some());
    assert_eq!(first, second);
}

#[test]
fn fingerprint_changes_on_content() {
    let h = history();
    let before = boundary_fingerprint(&h, 3).unwrap();

    let mut changed = h.clone();
    changed[2].content.push_str(" (edited)");
    let after = boundary_fingerprint(&changed, 3).unwrap();

    assert_ne!(before, after);
}

#[test]
fn fingerprint_changes_on_role() {
    let h = history();
    let before = boundary_fingerprint(&h, 3).unwrap();

    let mut changed = h.clone();
    changed[2].role = Role::Tool;
    let after = boundary_fingerprint(&changed, 3).unwrap();

    assert_ne!(before, after);
}

#[test]
fn fingerprint_changes_on_message_id() {
    let h = history();
    let before = boundary_fingerprint(&h, 3).unwrap();

    let mut changed = h.clone();
    changed[2].message_id = 99;
    let after = boundary_fingerprint(&changed, 3).unwrap();

    assert_ne!(before, after);
}

#[test]
fn fingerprint_ignores_far_messages() {
    let h = history();
    let before = boundary_fingerprint(&h, 3).unwrap();

    let mut changed = h.clone();
    // cut = 3，cut - 3 = 0，不在边界两侧。
    changed[0].content.push_str(" (edited)");
    changed[0].message_id = 77;
    let after = boundary_fingerprint(&changed, 3).unwrap();

    assert_eq!(before, after);
}

#[test]
fn fingerprint_rejects_edges() {
    let h = history();
    assert_eq!(boundary_fingerprint(&h, 0), None);
    assert_eq!(boundary_fingerprint(&h, h.len() + 1), None);

    // 边界前一条缺少 message_id。
    let mut no_prev_id = h.clone();
    no_prev_id[2].message_id = 0;
    assert_eq!(boundary_fingerprint(&no_prev_id, 3), None);

    // 边界后一条缺少 message_id。
    let mut no_next_id = h.clone();
    no_next_id[3].message_id = 0;
    assert_eq!(boundary_fingerprint(&no_next_id, 3), None);
}

#[test]
fn fingerprint_accepts_tail_boundary() {
    let h = history();
    // 摘要覆盖整个历史：cut == len 合法，锚定最后一条消息。
    let tail = boundary_fingerprint(&h, h.len()).expect("tail boundary anchors last message");
    let mut changed = h.clone();
    let last = changed.len() - 1;
    changed[last].content.push_str(" (edited)");
    assert_ne!(tail, boundary_fingerprint(&changed, changed.len()).unwrap());

    // 最后一条缺少 message_id 时无法锚定。
    let mut no_tail_id = h.clone();
    let last = no_tail_id.len() - 1;
    no_tail_id[last].message_id = 0;
    assert_eq!(boundary_fingerprint(&no_tail_id, no_tail_id.len()), None);
}

// ── 1a: 摘要伪消息与 token 估算 ──

#[test]
fn pseudo_message_shape() {
    let pseudo = summary_pseudo_message("用户要求实现压缩功能。");

    assert_eq!(pseudo.role, Role::User);
    assert_eq!(pseudo.message_id, 0);
    assert!(pseudo.content.starts_with(SUMMARY_PREFIX));
    assert!(pseudo.content.contains("用户要求实现压缩功能。"));
    assert!(pseudo.estimated_tokens > 0);
}

#[test]
fn summary_tokens_nonzero() {
    let non_empty = checkpoint("s1", 3, "一段非空摘要");
    assert!(non_empty.summary_tokens() > 0);

    let empty = checkpoint("s1", 3, "");
    assert_eq!(empty.summary_tokens(), 0);
}

// ── 1b: CheckpointStore ──

/// 内存版 `CheckpointStore`，仅用于测试。
#[derive(Default)]
struct FakeCheckpointStore {
    inner: Mutex<HashMap<(String, usize), CompactionCheckpoint>>,
}

impl CheckpointStore for FakeCheckpointStore {
    fn latest_checkpoint(
        &self,
        session_id: &str,
    ) -> Result<Option<CompactionCheckpoint>, SessionError> {
        let guard = self.inner.lock().expect("fake store poisoned");
        Ok(guard
            .values()
            .filter(|cp| cp.session_id == session_id)
            .max_by_key(|cp| cp.up_to_index)
            .cloned())
    }

    fn insert_checkpoint(&self, cp: &CompactionCheckpoint) -> Result<(), SessionError> {
        let mut guard = self.inner.lock().expect("fake store poisoned");
        // UPSERT：同一 (session_id, up_to_index) 覆盖。
        guard.insert((cp.session_id.clone(), cp.up_to_index), cp.clone());
        Ok(())
    }

    fn list_checkpoints(
        &self,
        session_id: &str,
    ) -> Result<Vec<CompactionCheckpoint>, SessionError> {
        let guard = self.inner.lock().expect("fake store poisoned");
        let mut list: Vec<_> = guard
            .values()
            .filter(|cp| cp.session_id == session_id)
            .cloned()
            .collect();
        list.sort_by_key(|cp| cp.up_to_index);
        Ok(list)
    }
}

#[test]
fn store_is_object_safe() {
    let store = FakeCheckpointStore::default();
    let _: &dyn CheckpointStore = &store;
}

#[test]
fn fake_store_roundtrip() {
    let store = FakeCheckpointStore::default();

    store
        .insert_checkpoint(&checkpoint("s1", 4, "first"))
        .unwrap();
    store
        .insert_checkpoint(&checkpoint("s1", 8, "second"))
        .unwrap();

    let list = store.list_checkpoints("s1").unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].up_to_index, 4);
    assert_eq!(list[1].up_to_index, 8);

    let latest = store.latest_checkpoint("s1").unwrap().unwrap();
    assert_eq!(latest.up_to_index, 8);
    assert_eq!(latest.summary, "second");

    // UPSERT：同一 (session_id, up_to_index) 覆盖，不新增记录。
    let mut overwritten = checkpoint("s1", 8, "second (recomputed)");
    overwritten.updated_at = 2_000;
    store.insert_checkpoint(&overwritten).unwrap();

    let list = store.list_checkpoints("s1").unwrap();
    assert_eq!(list.len(), 2);
    let latest = store.latest_checkpoint("s1").unwrap().unwrap();
    assert_eq!(latest.up_to_index, 8);
    assert_eq!(latest.summary, "second (recomputed)");
    assert_eq!(latest.updated_at, 2_000);

    // 其它会话互不影响。
    assert!(store.latest_checkpoint("s2").unwrap().is_none());
}

// ── 1b: 回合内压缩基础类型 ──

#[test]
fn core_default_policy_is_enabled() {
    // core `Default` 必须反映产品缺省（开），与 config 层缺省一致（P2-21）。
    let policy = InTurnPolicy::default();
    assert!(policy.enabled, "core InTurnPolicy 缺省应为开启");
    assert!(policy.apply_to_sub_agents);
    assert_eq!(policy.trigger_ratio, 0.80);
    assert_eq!(policy.max_per_turn, 2);
}

#[test]
fn in_turn_policy_defaults() {
    let policy = CompactionPolicy::default().in_turn;

    // Default 与产品缺省一致（开）；未装配执行器时触发判定安全空转。
    assert!(policy.enabled);
    assert!(policy.apply_to_sub_agents);
    assert_eq!(policy.trigger_ratio, 0.80);
    assert_eq!(policy.min_iteration, 3);
    assert_eq!(policy.keep_recent_iterations, 2);
    assert_eq!(policy.max_per_turn, 2);
    assert_eq!(policy.max_summary_tokens, 1500);
    assert_eq!(policy.failure_cooldown_iterations, 5);
}

#[test]
fn turn_fold_state_initial() {
    let state = TurnFoldState::default();

    // 守卫状态独立于折叠结果：首次成功前 fold 为空，但计数/冷却已可生效。
    assert!(state.fold.is_none());
    assert_eq!(state.compactions_done, 0);
    assert_eq!(state.last_failure_iteration, None);
}

#[test]
fn agent_loop_context_has_turn_fields() {
    let ctx = AgentLoopContext {
        session_id: "sess-in-turn".into(),
        history: Vec::new(),
        working_dir: PathBuf::from("/tmp"),
        config: LlmConfig::default(),
        cancel_token: CancellationToken::new(),
        context_trimmer: Arc::new(NoopTrimmer),
        global_tx: None,
        permission_rules: None,
        bash_confirm_mode: true,
        agent_kind: AgentKind::Primary,
        depth: 0,
        parent_session_id: "sess-in-turn".into(),
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        next_message_seq: 1,
        checkpoint: None,
        system_tokens_override: None,
        compaction: CompactionPolicy::default(),
        event_publisher: None,
        turn_start_index: 0,
        turn_fold_state: TurnFoldState::default(),
        in_turn_compactor: None,
        in_turn_echo: None,
    };

    assert_eq!(ctx.turn_start_index, 0);
    assert!(ctx.turn_fold_state.fold.is_none());
    assert_eq!(ctx.turn_fold_state.compactions_done, 0);
    assert_eq!(ctx.turn_fold_state.last_failure_iteration, None);
    assert!(ctx.in_turn_compactor.is_none());
}
