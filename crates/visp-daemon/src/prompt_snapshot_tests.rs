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
