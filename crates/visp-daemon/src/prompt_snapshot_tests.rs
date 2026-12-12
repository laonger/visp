//! prompt 快照捕获测试（步骤 3a）。
//!
//! 隔离策略与 `reload_tests` 一致：`VISP_CONFIG_DIR` 指向临时空目录，
//! 避免读到真实 `~/.config/visp`；全部用例 `#[serial]`。

use super::*;

use std::fs;
use std::path::Path;

use serial_test::serial;
use tempfile::TempDir;
use visp_config::LlmConfig;
use visp_core::agent_definition::{AgentDefinition, AgentMode};
use visp_core::agent_registry::AgentRegistry;
use visp_core::tool::{Tool, ToolContext, ToolResult};

struct MockTool {
    name: &'static str,
    category: &'static str,
}

#[async_trait::async_trait]
impl Tool for MockTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "Mock tool for prompt snapshot tests"
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }

    fn category(&self) -> &str {
        self.category
    }

    async fn execute(&self, _args: serde_json::Value, _ctx: &ToolContext) -> ToolResult {
        ToolResult::success("mock executed")
    }
}

/// 隔离全局配置的测试环境。
struct TestEnv {
    /// 仅用于保活临时目录（drop 时删除）。
    _config: TempDir,
    project: TempDir,
    prev_config_dir: Option<String>,
}

impl TestEnv {
    fn new() -> Self {
        let config = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        let prev_config_dir = std::env::var("VISP_CONFIG_DIR").ok();
        unsafe { std::env::set_var("VISP_CONFIG_DIR", config.path()) };
        Self {
            _config: config,
            project,
            prev_config_dir,
        }
    }

    fn project(&self) -> &Path {
        self.project.path()
    }

    /// 写入项目 system prompt 模板（base 模板来源）。
    fn write_system_prompt(&self, content: &str) {
        let visp_dir = self.project().join(".visp");
        fs::create_dir_all(&visp_dir).unwrap();
        fs::write(visp_dir.join("system-prompt.md"), content).unwrap();
    }

    /// 追加一条 alwaysApply 规则并返回其路径。
    fn write_rule(&self, name: &str, body: &str) -> std::path::PathBuf {
        let rules_dir = self.project().join(".visp").join("rules");
        fs::create_dir_all(&rules_dir).unwrap();
        let path = rules_dir.join(name);
        fs::write(&path, format!("---\nalwaysApply: true\n---\n{body}")).unwrap();
        path
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        match &self.prev_config_dir {
            Some(value) => unsafe { std::env::set_var("VISP_CONFIG_DIR", value) },
            None => unsafe { std::env::remove_var("VISP_CONFIG_DIR") },
        }
    }
}

fn test_llm() -> LlmConfig {
    LlmConfig {
        provider: Some("anthropic".into()),
        model: "claude-sonnet".into(),
        ..Default::default()
    }
}

fn registry_with_tools() -> Arc<ToolRegistry> {
    let registry = ToolRegistry::new();
    registry
        .register(Arc::new(MockTool {
            name: "read_file",
            category: "common",
        }))
        .unwrap();
    registry
        .register(Arc::new(MockTool {
            name: "grep",
            category: "common",
        }))
        .unwrap();
    Arc::new(registry)
}

/// 准备项目文件 + 依赖；调用前需先建好 `TestEnv` 并写入模板/规则。
fn make_deps(
    env: &TestEnv,
    tools: Arc<ToolRegistry>,
    store: Arc<SqliteSessionStore>,
) -> SnapshotDeps {
    let rule_engine = Arc::new(RuleEngine::new(env.project()).unwrap());
    SnapshotDeps {
        tool_registry: tools,
        rule_engine,
        agent_appendix: "## Agent appendix\n- delegate work".into(),
        store,
        working_dir: env.project().to_path_buf(),
        agent_kind: AgentKind::Primary,
        max_context_tokens: 8000,
        output_tokens: 1000,
        trimmer: None,
        provider: None,
    }
}

fn expected_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[tokio::test]
#[serial]
async fn capture_writes_record() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one\n- be nice");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    let outcome = capture_and_upsert(&deps, &llm).await.unwrap();
    assert_eq!(outcome, UpsertOutcome::Inserted);

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("snapshot should exist");

    assert_eq!(got.hash, expected_hash(&got.prompt_text));
    // system prompt 与 agent appendix / rule 都进入了快照文本。
    assert!(got.prompt_text.contains("You are a test agent."));
    assert!(got.prompt_text.contains("## Agent appendix"));
    assert!(got.prompt_text.contains("Rule one"));
    // tools_json 也参与拼接（有注册工具时不空）。
    assert!(got.prompt_text.contains("read_file"));
}

#[tokio::test]
#[serial]
async fn capture_twice_same_content() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let before = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .unwrap();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Unchanged
    );

    let after = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.created_at, before.created_at);
    assert_eq!(after.updated_at, before.updated_at);
}

#[tokio::test]
#[serial]
async fn capture_updates_on_change() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let before = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .unwrap();

    // 新增一条规则并重载，快照内容随之变化。
    env.write_rule("two.md", "# Rule two\n- new rule");
    deps.rule_engine.reload().unwrap();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Updated
    );

    let after = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .unwrap();
    assert_eq!(after.created_at, before.created_at);
    assert_ne!(after.hash, before.hash);
    assert!(after.prompt_text.contains("Rule two"));
}

#[tokio::test]
#[serial]
async fn capture_key_fields() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("snapshot keyed by provider/model/cwd should exist");
    assert_eq!(got.provider, "anthropic");
    assert_eq!(got.model, "claude-sonnet");
    assert_eq!(got.cwd, cwd);
}

#[test]
#[serial]
fn tools_json_participates_in_hash() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let llm = test_llm();

    let with_tools = make_deps(&env, registry_with_tools(), store.clone());
    let without_tools = make_deps(&env, Arc::new(ToolRegistry::new()), store);

    let a = build_record(&with_tools, &llm);
    let b = build_record(&without_tools, &llm);

    assert_ne!(a.hash, b.hash);
    assert!(a.prompt_text.contains("read_file"));
    assert!(!b.prompt_text.contains("read_file"));
}

fn agent_def(name: &str, mode: AgentMode, system_prompt: &str) -> AgentDefinition {
    AgentDefinition {
        name: name.to_string(),
        description: format!("{name} agent"),
        mode,
        model: None,
        temperature: None,
        steps: None,
        permission: vec![],
        allowed_sub_agents: Vec::new(),
        system_prompt: system_prompt.to_string(),
    }
}

/// 主 agent `default` + 两个 sub-agent 的测试 registry。
fn registry_with_agents() -> AgentRegistry {
    let mut registry = AgentRegistry::new();
    registry
        .register(agent_def(
            "default",
            AgentMode::Primary,
            "DEFAULT-MAIN-PROMPT",
        ))
        .unwrap();
    registry
        .register(agent_def("explorer", AgentMode::Subagent, "EXPLORER-SYS"))
        .unwrap();
    registry
        .register(agent_def("fixer", AgentMode::Subagent, "FIXER-SYS"))
        .unwrap();
    registry
}

#[test]
fn build_agent_appendix_uses_default_agent_and_subagents() {
    let registry = registry_with_agents();

    let appendix = build_agent_appendix(&registry);

    // 主 agent 的 system prompt 在前。
    assert!(
        appendix.starts_with("DEFAULT-MAIN-PROMPT"),
        "appendix: {appendix}"
    );
    // sub-agent 委派指南包含各自名称。
    assert!(appendix.contains("## Delegation Guidelines"));
    assert!(appendix.contains("`explorer`"));
    assert!(appendix.contains("`fixer`"));
}

#[test]
fn build_agent_appendix_empty_registry() {
    assert_eq!(build_agent_appendix(&AgentRegistry::new()), "");
}

#[tokio::test]
#[serial]
async fn capture_for_config_writes_key_and_appendix() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let llm = test_llm();
    let registry = registry_with_agents();

    let outcome = capture_for_config(
        store.clone(),
        registry_with_tools(),
        Arc::new(RuleEngine::new(env.project()).unwrap()),
        &registry,
        env.project(),
        &llm,
        None,
    )
    .await
    .unwrap();
    assert_eq!(outcome, UpsertOutcome::Inserted);

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("snapshot keyed by provider/model/cwd should exist");

    assert_eq!(got.provider, "anthropic");
    assert_eq!(got.model, "claude-sonnet");
    assert_eq!(got.cwd, cwd);
    assert_eq!(got.hash, expected_hash(&got.prompt_text));
    // base 模板与主 agent appendix 都进入了快照文本。
    assert!(got.prompt_text.contains("You are a test agent."));
    assert!(got.prompt_text.contains("DEFAULT-MAIN-PROMPT"));
}

// ── 步骤 5a：SnapshotTracker + reload 钩子 ──────────────────────────────────

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use arc_swap::ArcSwap;
use visp_config::DaemonConfig;

use crate::reload::{ReloadCore, ReloadDomain};

fn test_llm_with(provider: &str, model: &str) -> LlmConfig {
    LlmConfig {
        provider: Some(provider.into()),
        model: model.into(),
        ..Default::default()
    }
}

/// 测试用 reload 核心（project 为临时目录，单 agent 模式）。
fn make_reload_core(env: &TestEnv) -> ReloadCore {
    ReloadCore::new(
        Arc::new(RuleEngine::new(env.project()).unwrap()),
        registry_with_tools(),
        Arc::new(ArcSwap::from_pointee(
            visp_agent::agent_loader::load_agents(&[], &[]),
        )),
        Vec::new(),
        None,
        env.project().to_path_buf(),
    )
}

fn sqlite_config(path: &Path) -> Arc<DaemonConfig> {
    let mut config = DaemonConfig::default();
    config.storage.driver = "sqlite".into();
    config.storage.path = path.to_string_lossy().into_owned();
    Arc::new(config)
}

/// 轮询等待条件成立（最多 2s，每 10ms 一次）。
///
/// 捕获已改为后台 task（fire-and-forget），钩子/服务路径不再同步完成；
/// 测试统一用此 helper 等待可观测结果，避免短暂 sleep 造成的 flaky。
async fn wait_until(mut cond: impl FnMut() -> bool, what: &str) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("等待超时（2s）：{what}");
}

#[test]
fn tracker_register_and_iterate() {
    let tracker = SnapshotTracker::new();
    let project_a = Path::new("/tmp/project-a");
    let project_b = Path::new("/tmp/project-b");

    tracker.register(project_a, &test_llm_with("anthropic", "claude-sonnet"));
    tracker.register(project_b, &test_llm_with("openai", "gpt-snapshot"));
    // 同 key（provider/model/cwd 相同）再次注册 → 覆盖为最新配置。
    tracker.register(
        project_a,
        &LlmConfig {
            max_output_tokens: 4096,
            ..test_llm_with("anthropic", "claude-sonnet")
        },
    );

    let entries = tracker.iter();
    assert_eq!(entries.len(), 2, "同 key 应覆盖而非追加");

    let a = entries
        .iter()
        .find(|(cwd, _)| cwd.as_path() == project_a)
        .expect("project-a 条目");
    assert_eq!(a.1.max_output_tokens, 4096, "应保留最新注册值");

    let b = entries
        .iter()
        .find(|(cwd, _)| cwd.as_path() == project_b)
        .expect("project-b 条目");
    assert_eq!(b.1.model, "gpt-snapshot");
}

#[tokio::test]
#[serial]
async fn reload_hook_fires_on_success() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");

    let calls = Arc::new(AtomicUsize::new(0));
    let seen_rules = Arc::new(StdMutex::new(String::new()));
    let calls_hook = calls.clone();
    let seen_hook = seen_rules.clone();

    let core = make_reload_core(&env).with_snapshot_hook(Arc::new(
        move |rules: &Arc<RuleEngine>, _tools: &Arc<ToolRegistry>, _agents: &Arc<AgentRegistry>| {
            let calls_hook = calls_hook.clone();
            let seen_hook = seen_hook.clone();
            let rules = rules.clone();
            Box::pin(async move {
                calls_hook.fetch_add(1, Ordering::SeqCst);
                *seen_hook.lock().unwrap() = rules.get_active_rules();
            })
        },
    ));

    // 触发真实变更后重载。
    env.write_rule("two.md", "# Rule two\n- new rule");
    let items = core.reload_domains(&[ReloadDomain::Rules]).await;

    assert!(
        items[0].success && items[0].changes > 0,
        "本次重载应有变更：{:?}",
        items[0]
    );
    // 钩子在后台 task 中运行，轮询等待其完成。
    wait_until(
        || calls.load(Ordering::SeqCst) == 1,
        "钩子被调用一次（后台 task）",
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "钩子应被调用一次");
    assert!(
        seen_rules.lock().unwrap().contains("Rule two"),
        "钩子应看到重载后的最新规则"
    );
}

#[tokio::test]
#[serial]
async fn reload_hook_skipped_on_no_change() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_hook = calls.clone();
    let core = make_reload_core(&env).with_snapshot_hook(Arc::new(
        move |_rules: &Arc<RuleEngine>,
              _tools: &Arc<ToolRegistry>,
              _agents: &Arc<AgentRegistry>| {
            let calls_hook = calls_hook.clone();
            Box::pin(async move {
                calls_hook.fetch_add(1, Ordering::SeqCst);
            })
        },
    ));

    // 不修改文件直接重载：领域成功但无变更，钩子不应触发。
    let items = core.reload_domains(&[ReloadDomain::Rules]).await;
    assert!(items[0].success);
    assert_eq!(items[0].changes, 0);
    // 钩子即便被触发也是后台 task；给一小段窗口确认它确实没有被调用。
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0, "无变更时不触发钩子");

    // 显式路径（reload_all）同样遵守该守卫。
    let items = core.reload_all().await;
    assert!(items.iter().all(|item| item.changes == 0));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "reload_all 无变更时也不触发钩子"
    );
}

#[tokio::test]
#[serial]
async fn reload_updates_snapshot() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let db_dir = TempDir::new().unwrap();
    let daemon_config = sqlite_config(&db_dir.path().join("daemon.sqlite"));
    let llm = test_llm();

    let rule_engine = Arc::new(RuleEngine::new(env.project()).unwrap());
    let tools = registry_with_tools();
    let core = ReloadCore::new(
        rule_engine.clone(),
        tools.clone(),
        Arc::new(ArcSwap::from_pointee(
            visp_agent::agent_loader::load_agents(&[], &[]),
        )),
        Vec::new(),
        None,
        env.project().to_path_buf(),
    );
    let tracker = Arc::new(SnapshotTracker::new());
    tracker.register(env.project(), &llm);
    let core = install_snapshot_hook(core, tracker, daemon_config.clone());

    // 首次捕获（模拟启动期）。
    let agents = core.agent_registry_snapshot();
    let store = Arc::new(SqliteSessionStore::open(&daemon_config.storage.path).unwrap());
    capture_for_config(
        store,
        tools,
        rule_engine,
        &agents,
        env.project(),
        &llm,
        None,
    )
    .await
    .unwrap();

    let cwd = env.project().to_string_lossy().into_owned();
    let read = SqliteSessionStore::open(&daemon_config.storage.path).unwrap();
    let before = read
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("初始快照");

    // 触发 reload（钩子应重捕快照）。
    env.write_rule("two.md", "# Rule two\n- new rule");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let items = core.reload_domains(&[ReloadDomain::Rules]).await;
    assert!(items[0].success && items[0].changes > 0);

    // 钩子在后台 task 中重捕，轮询等待 hash 更新。
    wait_until(
        || {
            read.get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
                .ok()
                .flatten()
                .is_some_and(|snapshot| snapshot.hash != before.hash)
        },
        "reload 后快照 hash 更新（后台重捕）",
    )
    .await;

    let after = read
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("reload 后快照仍在");
    assert_ne!(after.hash, before.hash, "hash 应随规则变化");
    assert_eq!(after.created_at, before.created_at, "created_at 不应变化");
    assert!(
        after.updated_at > before.updated_at,
        "updated_at 应刷新：before={} after={}",
        before.updated_at,
        after.updated_at
    );
    assert!(after.prompt_text.contains("Rule two"));
}

#[tokio::test]
#[serial]
async fn reload_after_model_switch() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let db_dir = TempDir::new().unwrap();
    let daemon_config = sqlite_config(&db_dir.path().join("daemon.sqlite"));

    // 模拟启动默认模型 + 一次 ConfigUpdate 切换后的模型。
    let llm_default = test_llm_with("anthropic", "claude-sonnet");
    let llm_switched = test_llm_with("openai", "gpt-snapshot");

    let rule_engine = Arc::new(RuleEngine::new(env.project()).unwrap());
    let tools = registry_with_tools();
    let core = ReloadCore::new(
        rule_engine.clone(),
        tools.clone(),
        Arc::new(ArcSwap::from_pointee(
            visp_agent::agent_loader::load_agents(&[], &[]),
        )),
        Vec::new(),
        None,
        env.project().to_path_buf(),
    );
    let tracker = Arc::new(SnapshotTracker::new());
    tracker.register(env.project(), &llm_default);
    tracker.register(env.project(), &llm_switched);
    let core = install_snapshot_hook(core, tracker, daemon_config.clone());

    // 两个 key 各自先捕获一次。
    let agents = core.agent_registry_snapshot();
    let store = Arc::new(SqliteSessionStore::open(&daemon_config.storage.path).unwrap());
    for llm in [&llm_default, &llm_switched] {
        capture_for_config(
            store.clone(),
            tools.clone(),
            rule_engine.clone(),
            &agents,
            env.project(),
            llm,
            None,
        )
        .await
        .unwrap();
    }

    let cwd = env.project().to_string_lossy().into_owned();
    let read = SqliteSessionStore::open(&daemon_config.storage.path).unwrap();
    let before_default = read
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("默认模型快照");
    let before_switched = read
        .get_prompt_snapshot("openai", "gpt-snapshot", &cwd)
        .unwrap()
        .expect("切换后模型快照");

    env.write_rule("two.md", "# Rule two\n- new rule");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let items = core.reload_domains(&[ReloadDomain::Rules]).await;
    assert!(items[0].success && items[0].changes > 0);

    // 钩子在后台 task 中重捕两个 key，轮询等待两者都更新。
    wait_until(
        || {
            let default_updated = read
                .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
                .ok()
                .flatten()
                .is_some_and(|snapshot| snapshot.hash != before_default.hash);
            let switched_updated = read
                .get_prompt_snapshot("openai", "gpt-snapshot", &cwd)
                .ok()
                .flatten()
                .is_some_and(|snapshot| snapshot.hash != before_switched.hash);
            default_updated && switched_updated
        },
        "reload 后两个模型的快照都更新（后台重捕）",
    )
    .await;

    let after_default = read
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("默认模型快照仍在");
    let after_switched = read
        .get_prompt_snapshot("openai", "gpt-snapshot", &cwd)
        .unwrap()
        .expect("切换后模型快照仍在");

    assert_ne!(
        after_default.hash, before_default.hash,
        "默认模型快照应随 reload 更新"
    );
    assert_eq!(
        after_default.created_at, before_default.created_at,
        "created_at 不应变化"
    );
    assert!(after_default.updated_at > before_default.updated_at);

    assert_ne!(
        after_switched.hash, before_switched.hash,
        "切换后模型快照应随 reload 更新"
    );
    assert_eq!(
        after_switched.created_at, before_switched.created_at,
        "created_at 不应变化"
    );
    assert!(after_switched.updated_at > before_switched.updated_at);
}

// ── 步骤 6：探测 LLM 调用估算 prompt token 数 ──────────────────────────────

use std::pin::Pin;

use futures::Stream;
use visp_config::LlmModelConfig;
use visp_core::error::LlmError;
use visp_core::message::{Message, ToolDefinition};
use visp_core::provider::{ChatEvent, LlmProvider};
use visp_llm::mock::MockProvider;

/// 构造一条 `UsageInfo`（其余字段取零值）。
fn usage_event(input_tokens: u32) -> ChatEvent {
    ChatEvent::UsageInfo {
        input_tokens,
        output_tokens: 2,
        tool_calls: 0,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: 0,
        cost: None,
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
    }
}

/// 统计 `chat_stream` 调用次数的 provider（委托 MockProvider 产流）。
struct CountingProvider {
    events: Vec<ChatEvent>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LlmProvider for CountingProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        MockProvider::new(self.events.clone())
            .chat_stream(messages, tools, config, cancel)
            .await
    }
}

/// 构造失败探针：`chat_stream` 直接返回错误。
struct FailingProvider;

#[async_trait::async_trait]
impl LlmProvider for FailingProvider {
    async fn chat_stream(
        &self,
        _messages: &[Message],
        _tools: &[ToolDefinition],
        _config: &LlmConfig,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        Err(LlmError::Network("mock probe failure".into()))
    }
}

fn llm_model_config(name: &str, model: &str) -> LlmModelConfig {
    LlmModelConfig {
        name: name.into(),
        protocol: "openai".into(),
        wire: None,
        provider: None,
        model: model.into(),
        api_key: Some("test-key".into()),
        base_url: Some("http://127.0.0.1:1".into()),
        temperature: None,
        max_output_tokens: None,
        max_context_tokens: None,
        thinking_budget_tokens: None,
        use_tool: None,
        image_generation: None,
        extra: std::collections::HashMap::new(),
    }
}

#[tokio::test]
#[serial]
async fn capture_records_token_usage() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let mut deps = make_deps(&env, registry_with_tools(), store.clone());
    deps.provider = Some(Arc::new(MockProvider::new(vec![
        ChatEvent::TextDelta("2".into()),
        usage_event(123),
        ChatEvent::Done,
    ])));
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("snapshot should exist");
    assert_eq!(got.tokens, Some(123), "应记录探针返回的 input_tokens");
}

#[tokio::test]
#[serial]
async fn capture_llm_failure_tokens_null() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let mut deps = make_deps(&env, registry_with_tools(), store.clone());
    deps.provider = Some(Arc::new(FailingProvider));
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted,
        "探针失败不应阻止快照写入"
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("snapshot should exist");
    assert_eq!(got.tokens, None, "探针失败时 tokens 应为 NULL");
}

#[tokio::test]
#[serial]
async fn unchanged_skips_llm_call() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let mut deps = make_deps(&env, registry_with_tools(), store.clone());
    deps.provider = Some(Arc::new(CountingProvider {
        events: vec![usage_event(10), ChatEvent::Done],
        calls: calls.clone(),
    }));
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Inserted
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "首次捕获应调用一次探针");

    assert_eq!(
        capture_and_upsert(&deps, &llm).await.unwrap(),
        UpsertOutcome::Unchanged
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "内容未变时不应再次调用探针"
    );
}

#[test]
fn resolve_snapshot_provider_by_model_key() {
    let mut config = DaemonConfig::default();
    config.llm.models = vec![llm_model_config("Snapshot Model", "gpt-snapshot")];
    let llm = LlmConfig {
        provider: Some("openai".into()),
        model: "gpt-snapshot".into(),
        model_key: Some("openai/Snapshot Model".into()),
        ..Default::default()
    };

    assert!(
        resolve_snapshot_provider(&config, &llm).is_some(),
        "model_key 命中时应解析出 provider"
    );
}

#[test]
fn resolve_snapshot_provider_falls_back_to_provider_and_model() {
    let mut config = DaemonConfig::default();
    config.llm.models = vec![llm_model_config("Snapshot Model", "gpt-snapshot")];
    let llm = LlmConfig {
        provider: Some("openai".into()),
        model: "gpt-snapshot".into(),
        ..Default::default()
    };

    assert!(
        resolve_snapshot_provider(&config, &llm).is_some(),
        "model_key 缺失时应按 provider+model 回退命中"
    );
}

#[test]
fn resolve_snapshot_provider_none_when_unmatched() {
    let config = DaemonConfig::default();
    let llm = LlmConfig {
        provider: Some("openai".into()),
        model: "gpt-snapshot".into(),
        ..Default::default()
    };

    assert!(
        resolve_snapshot_provider(&config, &llm).is_none(),
        "无匹配模型配置时应返回 None"
    );
}

// ── 步骤 7：后台捕获（fire-and-forget）+ 捕获锁 ────────────────────────────

/// 记录并发探针数量的 provider（委托 MockProvider 产流）。
struct ConcurrencyProvider {
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LlmProvider for ConcurrencyProvider {
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<ChatEvent, LlmError>> + Send>>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(current, Ordering::SeqCst);
        // 拉长探针窗口，未串行化时两次捕获必然重叠。
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        MockProvider::new(vec![usage_event(42), ChatEvent::Done])
            .chat_stream(messages, tools, config, cancel)
            .await
    }
}

/// `spawn_snapshot_capture` 返回可等待句柄：await 后 DB 已写入、tracker 已登记。
#[tokio::test]
#[serial]
async fn spawn_capture_awaitable() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();
    let tracker = Arc::new(SnapshotTracker::new());
    assert!(tracker.iter().is_empty(), "捕获前 tracker 为空");

    let handle = spawn_snapshot_capture(deps, llm.clone(), tracker.clone());
    handle.await.expect("后台捕获任务不应 panic");

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("await 句柄后应已写入快照");
    assert_eq!(got.hash, expected_hash(&got.prompt_text));
    assert!(got.prompt_text.contains("You are a test agent."));

    let entries = tracker.iter();
    assert_eq!(entries.len(), 1, "捕获成功后应登记一条配置");
    assert_eq!(entries[0].0.as_path(), env.project());
    assert_eq!(entries[0].1.model, "claude-sonnet");
}

/// 并发 spawn 两次不同内容的捕获：捕获锁串行化探测，最终状态一致。
#[tokio::test]
#[serial]
async fn concurrent_captures_serialized() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let llm = test_llm();
    let tracker = Arc::new(SnapshotTracker::new());

    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let provider: Arc<dyn LlmProvider> = Arc::new(ConcurrencyProvider {
        active: active.clone(),
        peak: peak.clone(),
        calls: calls.clone(),
    });

    // 不同 appendix → hash 不同 → 两次捕获都必须真实探测（不会走 Unchanged 短路）。
    let mut deps_a = make_deps(&env, registry_with_tools(), store.clone());
    deps_a.agent_appendix = "## Agent appendix A".into();
    deps_a.provider = Some(provider.clone());
    let mut deps_b = make_deps(&env, registry_with_tools(), store.clone());
    deps_b.agent_appendix = "## Agent appendix B".into();
    deps_b.provider = Some(provider.clone());

    let handle_a = spawn_snapshot_capture(deps_a, llm.clone(), tracker.clone());
    let handle_b = spawn_snapshot_capture(deps_b, llm.clone(), tracker.clone());
    handle_a.await.expect("捕获任务 A 不应 panic");
    handle_b.await.expect("捕获任务 B 不应 panic");

    assert_eq!(calls.load(Ordering::SeqCst), 2, "两份不同内容各应探测一次");
    assert_eq!(
        peak.load(Ordering::SeqCst),
        1,
        "捕获锁应串行化探测调用，峰值并发为 1"
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let got = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .expect("同 key 最终应有一条快照");
    assert!(
        got.prompt_text.contains("## Agent appendix A")
            || got.prompt_text.contains("## Agent appendix B"),
        "最终快照应来自其中一次捕获"
    );
    assert_eq!(got.hash, expected_hash(&got.prompt_text));
    assert_eq!(got.tokens, Some(42));
    assert_eq!(tracker.iter().len(), 1, "同 key 只登记一条配置");
}

#[test]
fn assemble_prompt_text_appends_tools_json() {
    assert_eq!(assemble_prompt_text("sys", ""), "sys");
    assert_eq!(
        assemble_prompt_text("sys", r#"[{"name":"read_file"}]"#),
        "sys[{\"name\":\"read_file\"}]"
    );
}

#[test]
fn prompt_diff_shows_only_changed_region() {
    let diff = prompt_diff("a\nb\nc\nd\ne", "a\nB\nC\nd\ne");
    assert!(diff.contains("@@ -2,2 +2,2 @@"), "{diff}");
    assert!(diff.contains("- b"), "{diff}");
    assert!(diff.contains("+ B"), "{diff}");
    assert!(!diff.contains("- a"), "{diff}");
    assert!(!diff.contains("+ e"), "{diff}");
}

#[test]
fn prompt_diff_truncates_large_change() {
    let old: String = (0..500).map(|i| format!("old line {i}\n")).collect();
    let new: String = (0..500).map(|i| format!("new line {i}\n")).collect();
    let diff = prompt_diff(&old, &new);
    assert!(diff.contains("(diff truncated)"), "应标注截断");
    assert!(diff.len() < 20_000, "diff 输出需受字符上限约束");
}

#[test]
#[serial]
fn build_record_prompt_text_is_the_hashed_request_text() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store);
    let llm = test_llm();

    let record = build_record(&deps, &llm);
    assert!(record.prompt_text.contains("You are a test agent."));
    // tool 定义参与拼接，改名/改参数都会改变 hash。
    assert!(
        record.prompt_text.contains("read_file"),
        "prompt_text 应包含 tools JSON: {}",
        record.prompt_text
    );
    assert_eq!(record.hash, expected_hash(&record.prompt_text));
}
