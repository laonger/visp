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

#[test]
#[serial]
fn capture_writes_record() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one\n- be nice");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    let outcome = capture_and_upsert(&deps, &llm).unwrap();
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

#[test]
#[serial]
fn capture_twice_same_content() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).unwrap(),
        UpsertOutcome::Inserted
    );

    let cwd = env.project().to_string_lossy().into_owned();
    let before = store
        .get_prompt_snapshot("anthropic", "claude-sonnet", &cwd)
        .unwrap()
        .unwrap();

    assert_eq!(
        capture_and_upsert(&deps, &llm).unwrap(),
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

#[test]
#[serial]
fn capture_updates_on_change() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    env.write_rule("one.md", "# Rule one");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).unwrap(),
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
        capture_and_upsert(&deps, &llm).unwrap(),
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

#[test]
#[serial]
fn capture_key_fields() {
    let env = TestEnv::new();
    env.write_system_prompt("You are a test agent.");
    let store = Arc::new(SqliteSessionStore::open_in_memory().unwrap());
    let deps = make_deps(&env, registry_with_tools(), store.clone());
    let llm = test_llm();

    assert_eq!(
        capture_and_upsert(&deps, &llm).unwrap(),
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

#[test]
#[serial]
fn capture_for_config_writes_key_and_appendix() {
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
    )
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
        move |rules: &Arc<RuleEngine>, _tools: &Arc<ToolRegistry>, _agents: &AgentRegistry| {
            calls_hook.fetch_add(1, Ordering::SeqCst);
            *seen_hook.lock().unwrap() = rules.get_active_rules();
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
        move |_rules: &Arc<RuleEngine>, _tools: &Arc<ToolRegistry>, _agents: &AgentRegistry| {
            calls_hook.fetch_add(1, Ordering::SeqCst);
        },
    ));

    // 不修改文件直接重载：领域成功但无变更，钩子不应触发。
    let items = core.reload_domains(&[ReloadDomain::Rules]).await;
    assert!(items[0].success);
    assert_eq!(items[0].changes, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "无变更时不触发钩子");

    // 显式路径（reload_all）同样遵守该守卫。
    let items = core.reload_all().await;
    assert!(items.iter().all(|item| item.changes == 0));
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
    capture_for_config(store, tools, rule_engine, &agents, env.project(), &llm).unwrap();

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
        )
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
