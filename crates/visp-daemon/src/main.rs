mod config;
mod http;
mod server;
mod service;
mod shutdown;

use arc_swap::ArcSwap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

use visp_core::{
    agent::{AgentConfig, AgentTool, Envelope},
    agent_registry::AgentRegistry,
    context::ContextTrimmer,
    provider::LlmProvider,
    rules::RuleEngine,
    session::{InMemorySessionStore, SessionManager, SessionStatus, SessionStore},
    tool_registry::ToolRegistry,
};

use visp_agent::orchestrator::{CancelSignal, Orchestrator};
use visp_mcp::manager::McpManager;
use visp_tools::{
    bash::Bash,
    build_hint::{ArtifactAwareGrep, ArtifactAwareReadFile},
    codegraph::{
        CodeGraphContext, CodeGraphGetDetails, CodeGraphImpact, CodeGraphRebuild, CodeGraphSearch,
        CodeGraphTrace,
    },
    esbuild::RunEsbuildTool,
    fetch::WebFetch,
    file::{EditFile, ReadFile, WriteFile},
    python::RunPythonTool,
    search::{Glob, Grep},
};

use crate::config::{DaemonConfig, LlmModelConfig};
use crate::service::CoderDaemonService;

/// Register agent tools from the AgentRegistry into the ToolRegistry.
/// In single-agent mode (global_tx is None), agent tools are skipped.
fn register_agent_tools(
    tool_registry: &ToolRegistry,
    agent_registry: &AgentRegistry,
    global_tx: Option<&mpsc::Sender<Envelope>>,
) -> Result<(), String> {
    if global_tx.is_none() {
        return Ok(());
    }
    for agent_def in agent_registry.list_subagents() {
        let tool = Arc::new(AgentTool::new(
            agent_def.name.clone(),
            agent_def.description.clone(),
        ));
        tool_registry
            .register(tool)
            .map_err(|e| format!("register agent tool '{}': {e}", agent_def.name))?;
    }
    Ok(())
}

/// Scan command-line arguments for `--config-dir <value>`.
///
/// Returns the value following `--config-dir`, `None` if the flag is absent or
/// has no value following it.
fn parse_config_dir_from(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--config-dir" {
            return iter.next().cloned();
        }
    }
    None
}

/// Scan command-line arguments for `--http-addr <value>`.
///
/// Returns the value following `--http-addr`, `None` if the flag is absent or
/// has no value following it. The positional config-path argument is untouched.
fn parse_http_addr_from(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--http-addr" {
            return iter.next().cloned();
        }
    }
    None
}

/// Read the `--config-dir` override from the real process arguments.
fn parse_config_dir() -> Option<String> {
    parse_config_dir_from(&std::env::args().collect::<Vec<_>>())
}

/// Read the `--http-addr` override from the real process arguments.
fn parse_http_addr() -> Option<String> {
    parse_http_addr_from(&std::env::args().collect::<Vec<_>>())
}

/// Scan command-line arguments for `--listen-addr <value>` (gRPC listen address).
///
/// Returns the value following `--listen-addr`, `None` if the flag is absent
/// or has no value following it.
fn parse_listen_addr_from(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--listen-addr" {
            return iter.next().cloned();
        }
    }
    None
}

/// Read the `--listen-addr` override from the real process arguments.
fn parse_listen_addr() -> Option<String> {
    parse_listen_addr_from(&std::env::args().collect::<Vec<_>>())
}

/// Scan command-line arguments for `--monty-bin <value>`.
///
/// Returns the value following `--monty-bin`, `None` if the flag is absent or
/// has no value following it.
fn parse_monty_bin_from(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--monty-bin" {
            return iter.next().cloned();
        }
    }
    None
}

/// Read the `--monty-bin` override from the real process arguments.
fn parse_monty_bin() -> Option<String> {
    parse_monty_bin_from(&std::env::args().collect::<Vec<_>>())
}

/// Search PATH for a `monty` executable (fallback when no explicit path).
fn find_monty_in_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let executable_names: &[&str] = if cfg!(windows) {
        &["monty.exe", "monty"]
    } else {
        &["monty"]
    };
    for dir in std::env::split_paths(&path) {
        for name in executable_names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Scan command-line arguments for `--esbuild-bin <value>`.
fn parse_esbuild_bin_from(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--esbuild-bin" {
            return iter.next().cloned();
        }
    }
    None
}

/// Read the `--esbuild-bin` override from the real process arguments.
fn parse_esbuild_bin() -> Option<String> {
    parse_esbuild_bin_from(&std::env::args().collect::<Vec<_>>())
}

/// Wait for the process-level shutdown signal supported by the host OS.
///
/// Unix can receive SIGTERM from the desktop launcher, while Windows only
/// exposes Ctrl+C through Tokio's portable signal API. The desktop launcher
/// uses taskkill for the Windows close path.
#[cfg(unix)]
async fn wait_for_shutdown_signal() -> Result<(), Box<dyn std::error::Error>> {
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("SIGINT received, stopping server");
        }
        _ = sigterm.recv() => {
            tracing::info!("SIGTERM received, stopping server");
        }
    }
    Ok(())
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() -> Result<(), Box<dyn std::error::Error>> {
    tokio::signal::ctrl_c().await?;
    tracing::info!("Ctrl+C received, stopping server");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 0. If --config-dir is given, enter exclusive config mode: all config
    //    (daemon.toml, rules, skills, agents, AGENTS.md, system-prompt.md)
    //    is read only from that directory. Project .visp/, the visp-game
    //    layer, and all env-var config overrides are ignored. The directory
    //    is treated as read-only (never written). This must happen before
    //    any config loading.
    if let Some(dir) = parse_config_dir() {
        visp_config::path::set_exclusive_config_dir(Some(std::path::PathBuf::from(&dir)));
        tracing::info!(config_dir = %dir, "using exclusive config directory");
    }

    // 1. Initialize global config if not exists
    visp_config::init_config().map_err(|e| format!("init config: {e}"))?;

    // 1. Load config
    //    The first positional arg (not starting with -- and not a flag value)
    //    is the config file path. Flags like --config-dir/--http-addr and their
    //    values are skipped.
    let config_path = {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut config_path = None;
        let mut skip_next = false;
        for arg in &args {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg.starts_with("--") {
                // Skip the flag and its value
                skip_next = true;
                continue;
            }
            config_path = Some(std::path::PathBuf::from(arg));
            break;
        }
        config_path
    };
    let mut config: DaemonConfig =
        visp_config::load_config(config_path.as_deref()).map_err(|e| format!("config: {e}"))?;

    // Allow the launcher to override the HTTP listen address via CLI flag.
    if let Some(addr) = parse_http_addr() {
        config.daemon.http_listen_addr = addr;
    }
    // Allow the launcher to override the gRPC listen address via CLI flag
    // (desktop allocates a free port so leftover daemons can't collide on
    // the fixed default 50051).
    if let Some(addr) = parse_listen_addr() {
        config.daemon.listen_addr = addr;
    }

    // 2. Init observability (tracing subscriber stack)
    //    Guard lives for the lifetime of main; on drop it unwinds the subscriber.
    let _observability_guard = visp_observability::init::init_observability(
        &config.observability,
        &config.daemon.log_level,
    );

    tracing::info!(listen_addr = %config.daemon.listen_addr, "starting visp-daemon");

    // 3. Build model configs
    let model_configs = config.llm.effective_models();
    if model_configs.is_empty() {
        // Regenerate config with a placeholder model so the user has a template to edit
        let mut template_config = config;
        template_config.llm.models = vec![LlmModelConfig {
            name: "claude-sonnet-4-20250514".into(),
            protocol: "anthropic".into(),
            wire: None,
            provider: Some("Anthropic".into()),
            model: "claude-sonnet-4-20250514".into(),
            api_key: Some("YOUR_API_KEY".into()),
            base_url: None,
            temperature: None,
            max_output_tokens: None,
            max_context_tokens: None,
            thinking_budget_tokens: None,
            use_tool: None,
            image_generation: None,
            extra: HashMap::new(),
        }];
        template_config.llm.default = Some("Anthropic/claude-sonnet-4-20250514".into());
        let config_path = visp_config::path::daemon_toml_global()
            .ok_or_else(|| "HOME not set".to_string())
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
        let content = toml::to_string_pretty(&template_config)
            .map_err(|e| -> Box<dyn std::error::Error> { e.to_string().into() })?;
        let tmp = config_path.with_extension("toml.visp-tmp");
        std::fs::write(&tmp, &content)
            .map_err(|e| -> Box<dyn std::error::Error> { e.to_string().into() })?;
        std::fs::rename(&tmp, &config_path)
            .map_err(|e| -> Box<dyn std::error::Error> { e.to_string().into() })?;

        // Write error message to startup-error file for the launcher to display,
        // then exit. stdout/stderr are redirected to a log file by the launcher.
        let msg = format!(
            "No LLM models configured.\n\
             A template config has been written to:\n  {}\n\
             Please edit it with your API key, then restart visp.",
            config_path.display()
        );
        if let Some(err_file) = visp_config::path::startup_error_file() {
            let _ = std::fs::write(&err_file, &msg);
        }
        std::process::exit(1);
    }
    let model_keys: Vec<String> = model_configs.iter().map(|mc| mc.key()).collect();
    let default_protocol = model_configs
        .first()
        .map(|mc| mc.protocol.as_str())
        .unwrap_or("anthropic");
    let available_models = config.llm.available_models();

    tracing::info!(
        protocol = %default_protocol,
        models = %model_keys.join(", "),
        "LLM configured"
    );

    // 4. Create tool registry
    let tool_registry = ToolRegistry::new();
    let test_results_store = visp_core::new_test_results_store();
    let js_errors_store = visp_core::new_js_error_store();

    // ── 常用工具 ──
    tool_registry
        .register(Arc::new(Bash::from_toml(config.tool.get("bash"))))
        .map_err(|e| format!("register bash: {e}"))?;
    tool_registry
        .register(Arc::new(ArtifactAwareReadFile::new(ReadFile::from_toml(
            config.tool.get("read_file"),
        ))))
        .map_err(|e| format!("register read_file: {e}"))?;
    tool_registry
        .register(Arc::new(WriteFile::from_toml(
            config.tool.get("write_file"),
        )))
        .map_err(|e| format!("register write_file: {e}"))?;
    tool_registry
        .register(Arc::new(EditFile::from_toml(config.tool.get("edit_file"))))
        .map_err(|e| format!("register edit_file: {e}"))?;
    tool_registry
        .register(Arc::new(ArtifactAwareGrep::new(Grep::from_toml(
            config.tool.get("grep"),
        ))))
        .map_err(|e| format!("register grep: {e}"))?;
    tool_registry
        .register(Arc::new(Glob::from_toml(config.tool.get("glob"))))
        .map_err(|e| format!("register glob: {e}"))?;

    // ── 网络工具 ──
    tool_registry
        .register(Arc::new(WebFetch::from_toml(config.tool.get("webfetch"))))
        .map_err(|e| format!("register fetch_web: {e}"))?;

    // ── 代码分析工具 ──
    tool_registry
        .register(Arc::new(CodeGraphSearch::from_toml(
            config.tool.get("codegraph_search"),
        )))
        .map_err(|e| format!("register codegraph_search: {e}"))?;
    tool_registry
        .register(Arc::new(CodeGraphGetDetails::from_toml(
            config.tool.get("codegraph_get_details"),
        )))
        .map_err(|e| format!("register codegraph_get_details: {e}"))?;
    tool_registry
        .register(Arc::new(CodeGraphRebuild))
        .map_err(|e| format!("register codegraph_rebuild: {e}"))?;
    tool_registry
        .register(Arc::new(CodeGraphContext::from_toml(
            config.tool.get("codegraph_context"),
        )))
        .map_err(|e| format!("register codegraph_context: {e}"))?;
    tool_registry
        .register(Arc::new(CodeGraphTrace::from_toml(
            config.tool.get("codegraph_trace"),
        )))
        .map_err(|e| format!("register codegraph_trace: {e}"))?;
    tool_registry
        .register(Arc::new(CodeGraphImpact::from_toml(
            config.tool.get("codegraph_impact"),
        )))
        .map_err(|e| format!("register codegraph_impact: {e}"))?;

    // ── 技能工具（description 内嵌可用技能列表）──
    let cwd = std::env::current_dir()?;
    tool_registry
        .register(Arc::new(visp_tools::skill::SkillTool::new(&cwd)))
        .map_err(|e| format!("register skill: {e}"))?;

    // ── 游戏预览工具（LLM 决定何时打开预览抽屉）──
    tool_registry
        .register(Arc::new(visp_tools::preview::OpenGamePreviewTool))
        .map_err(|e| format!("register open_game_preview: {e}"))?;

    // ── 截图工具（LLM 截取预览抽屉中游戏画面）──
    tool_registry
        .register(Arc::new(visp_tools::capture::CaptureGamePreviewTool))
        .map_err(|e| format!("register capture_game_preview: {e}"))?;

    tool_registry
        .register(Arc::new(visp_tools::test_results::GetTestResultsTool {
            results: test_results_store.clone(),
            wait_timeout: std::time::Duration::from_secs(20),
            js_errors: js_errors_store.clone(),
        }))
        .map_err(|e| format!("register get_test_results: {e}"))?;

    tool_registry
        .register(Arc::new(visp_tools::js_errors::GetBrowserErrorsTool {
            errors: js_errors_store.clone(),
        }))
        .map_err(|e| format!("register get_browser_errors: {e}"))?;

    // ── Python 沙箱工具（monty 解释器 worker 池）──
    // monty_bin 解析优先级：--monty-bin CLI（desktop 打包路径）> daemon.toml
    // [tool.run_python] monty_bin > PATH 查找。均缺失时留空，执行时报错。
    let monty_bin = parse_monty_bin()
        .map(PathBuf::from)
        .or_else(|| {
            config
                .tool
                .get("run_python")
                .and_then(|v| v.get("monty_bin"))
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
        })
        .or_else(find_monty_in_path)
        .unwrap_or_default();
    if monty_bin.as_os_str().is_empty() {
        tracing::warn!("monty binary not configured; run_python tool will fail at execution");
    } else {
        tracing::info!(monty_bin = %monty_bin.display(), "run_python tool configured");
    }
    tool_registry
        .register(Arc::new(RunPythonTool::from_toml(
            config.tool.get("run_python"),
            monty_bin,
        )))
        .map_err(|e| format!("register run_python: {e}"))?;

    // ── JS 构建工具（esbuild 独立二进制，替代 Python build_inline.py 合并）──
    // esbuild_bin 解析优先级：--esbuild-bin CLI（desktop 打包路径）> daemon.toml
    // [tool.run_esbuild] esbuild_bin。均缺失时留空，执行时报错。
    let esbuild_bin = parse_esbuild_bin()
        .map(PathBuf::from)
        .or_else(|| {
            config
                .tool
                .get("run_esbuild")
                .and_then(|v| v.get("esbuild_bin"))
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
        })
        .unwrap_or_default();
    if esbuild_bin.as_os_str().is_empty() {
        tracing::warn!("esbuild binary not configured; run_esbuild tool will fail at execution");
    } else {
        tracing::info!(esbuild_bin = %esbuild_bin.display(), "run_esbuild tool configured");
    }
    tool_registry
        .register(Arc::new(RunEsbuildTool::from_toml(
            config.tool.get("run_esbuild"),
            esbuild_bin,
        )))
        .map_err(|e| format!("register run_esbuild: {e}"))?;

    let tool_registry = Arc::new(tool_registry);

    // ── 锁定核心工具（MCP 工具不能覆盖这些名称）──
    tool_registry.seal_core_tools();

    // 5. Initialize MCP Manager
    let mcp_manager = Arc::new(McpManager::new(config.mcp.servers.clone()));
    {
        let tr = tool_registry.clone();
        // 跟踪每个服务器已注册的工具名，用于重连时更新
        let mcp_tool_names: Arc<Mutex<HashMap<String, Vec<String>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let on_ready: visp_mcp::manager::OnToolsReady = Arc::new(move |server_name, tools| {
            let tool_names: Vec<String> = tools.iter().map(|t| t.name().to_string()).collect();

            // 获取已有的该服务器工具名列表（insert 返回旧值）
            let old_tool_names = {
                let mut map = mcp_tool_names.lock().unwrap();
                map.insert(server_name.to_string(), tool_names.clone())
                    .unwrap_or_default()
            };

            // 移除旧工具（第一次注册时 old_tool_names 为空列表，跳过）
            for old_name in &old_tool_names {
                if !tool_names.contains(old_name) {
                    // 工具名已不存在于新列表中，移除
                    let _ = tr.remove(old_name);
                }
            }

            // 注册/更新新工具
            for (i, tool) in tools.into_iter().enumerate() {
                let tool_name = &tool_names[i];
                let tool = Arc::from(tool); // Box → Arc
                if old_tool_names.contains(tool_name) {
                    // 重连场景：更新现有工具
                    if let Err(e) = tr.update(tool_name, tool) {
                        tracing::warn!("failed to update MCP tool '{tool_name}': {e}");
                    }
                } else {
                    // 首次注册场景
                    if let Err(e) = tr.register_mcp(tool) {
                        tracing::warn!("failed to register MCP tool '{tool_name}': {e}");
                    }
                }
            }
        });
        mcp_manager.start_all(on_ready).await;
    }

    // 6. Create rule engine
    let rule_engine = Arc::new(RuleEngine::new(&cwd)?);

    // 6.5. Create context trimmer
    // 无配置项时使用默认值；如需自定义，可通过结构体字面量注入：
    //   DefaultContextTrimmer { head_turns, tail_turns, tool_output_max_chars }
    let context_trimmer: Arc<dyn ContextTrimmer + Send + Sync> =
        Arc::new(visp_context::DefaultContextTrimmer {
            head_turns: 5,
            tail_turns: 10,
            tool_output_max_chars: 8_000,
        });

    // 7. Create session manager
    let store: Box<dyn SessionStore> = match config.storage.driver.as_str() {
        "memory" => Box::new(InMemorySessionStore::new()),
        "sqlite" => {
            let sqlite_store = visp_db::SqliteSessionStore::open(&config.storage.path)
                .map_err(|e| format!("failed to open sqlite store: {e}"))?;
            Box::new(sqlite_store)
        }
        other => {
            return Err(
                format!("unknown storage driver: {other} (expected 'sqlite' or 'memory')").into(),
            );
        }
    };
    let session_mgr = Arc::new(SessionManager::new(store));

    // 7.1. Reset orphaned Running sessions to Idle.
    // When daemon restarts, sessions that were Running in the previous
    // instance have no actual agent loop but retain Running status in DB.
    // Resetting them to Idle ensures they can accept new input.
    if let Ok(sessions) = session_mgr.list() {
        for session in &sessions {
            if session.status == SessionStatus::Running {
                tracing::info!(
                    session_id = %session.id,
                    "resetting orphaned Running session to Idle"
                );
                let _ = session_mgr.finish_loop(&session.id, SessionStatus::Idle);
            }
        }
    }

    // 7.2. Delete empty sessions (no messages).
    // Sessions created but never used (e.g. from aborted /new commands)
    // clutter the session list. Clean them up on startup.
    if let Ok(sessions) = session_mgr.list() {
        for session in &sessions {
            if let Ok(messages) = session_mgr.get_messages(&session.id)
                && messages.is_empty()
            {
                tracing::info!(
                    session_id = %session.id,
                    "deleting empty session (no messages)"
                );
                let _ = session_mgr.delete(&session.id);
            }
        }
    }

    // 8. Agent config
    let langfuse = &config.observability.langfuse;
    let langfuse_tags = if langfuse.tags.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&langfuse.tags).unwrap_or_default())
    };
    let langfuse_metadata = langfuse.metadata.as_ref().map(|meta| {
        meta.iter()
            .map(|(k, v)| {
                let val = match v {
                    toml::Value::String(s) => s.clone(),
                    toml::Value::Integer(i) => i.to_string(),
                    toml::Value::Float(f) => f.to_string(),
                    toml::Value::Boolean(b) => b.to_string(),
                    _ => serde_json::to_string(v).unwrap_or_default(),
                };
                (k.clone(), val)
            })
            .collect()
    });
    let agent_config = AgentConfig {
        soft_limit: config.agent.soft_limit,
        hard_limit: 200,
        doom_loop_threshold: config.agent.doom_loop_threshold,
        llm_retry_attempts: config.agent.llm_retry_attempts,
        llm_retry_base_delay_ms: config.agent.llm_retry_base_delay_ms,
        bash_confirm_mode: config.agent.bash_confirm_mode,
        file_max_size_bytes: config.agent.file_max_size_bytes,
        max_depth: config.agent.max_depth,
        max_concurrent_subagents: config.agent.max_concurrent_subagents,
        langfuse_enabled: langfuse.enabled,
        langfuse_user_id: langfuse.user_id.clone(),
        langfuse_tags,
        langfuse_environment: langfuse.environment.clone(),
        langfuse_release: langfuse.release.clone(),
        langfuse_version: langfuse.version.clone(),
        langfuse_public: langfuse.public,
        langfuse_metadata,
        langfuse_capture_input: langfuse.capture.input,
        langfuse_capture_output: langfuse.capture.output,
        langfuse_capture_max_chars: langfuse.capture.max_chars,
        langfuse_redact_secrets: langfuse.capture.redact_secrets,
    };

    // 8.5. Create provider HashMap
    let mut providers: HashMap<String, Arc<dyn LlmProvider>> = HashMap::new();
    for mc in &model_configs {
        match visp_llm::factory::create_llm_provider(mc) {
            Ok(provider) => {
                let key = mc.key();
                providers.insert(key, provider.clone());
                // 额外注册 {provider}/{model} 别名，使 agent 配置文件中的 model 字段
                // 可以使用更直观的格式，例如 "Opencode/deepseek-v4-flash"
                let provider_name = mc.provider.as_deref().unwrap_or(&mc.protocol);
                let model_alias = format!("{provider_name}/{}", mc.model);
                if model_alias != mc.key() {
                    providers.insert(model_alias, provider);
                }
            }
            Err(e) => {
                tracing::warn!(model_key = %mc.key(), error = %e, "failed to create provider");
            }
        }
    }

    // 8.6. Load agent definitions
    let mut builtin_overrides: Vec<visp_agent::agent_loader::BuiltinAgentOverride> = config
        .agent
        .builtin
        .iter()
        .map(|c| visp_agent::agent_loader::BuiltinAgentOverride {
            name: c.name.clone(),
            model: c.model.clone(),
            temperature: c.temperature,
            steps: c.steps,
        })
        .collect();

    // Wire llm.image_generation_model / llm.vision_model to builtin agents
    if let Some(ref key) = config.llm.image_generation_model {
        builtin_overrides.push(visp_agent::agent_loader::BuiltinAgentOverride {
            name: "painter".to_string(),
            model: Some(key.clone()),
            temperature: None,
            steps: None,
        });
    }
    if let Some(ref key) = config.llm.vision_model {
        builtin_overrides.push(visp_agent::agent_loader::BuiltinAgentOverride {
            name: "vision".to_string(),
            model: Some(key.clone()),
            temperature: None,
            steps: None,
        });
    }

    // Agent directories: global config dir (lower priority) → project dir (higher priority)
    // 独占配置模式下跳过项目 agents 目录（只从独占目录加载）。
    let mut agent_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(global_agents_dir) = visp_config::path::agents_dir_global()
        && global_agents_dir.exists()
    {
        agent_dirs.push(global_agents_dir);
    }
    if !visp_config::path::is_exclusive_config_mode() {
        let project_agents_dir = visp_config::path::agents_dir_project(&cwd);
        if project_agents_dir.exists() {
            agent_dirs.push(project_agents_dir);
        }
    }
    let agent_dir_refs: Vec<&Path> = agent_dirs.iter().map(|p| p.as_path()).collect();
    let agent_registry = Arc::new(ArcSwap::from_pointee(
        visp_agent::agent_loader::load_agents(&agent_dir_refs, &builtin_overrides),
    ));

    // 8.7. Create orchestration channels
    let (global_tx, global_rx) = mpsc::channel(256);
    let (cancel_tx, cancel_rx) = mpsc::channel::<CancelSignal>(16);
    let (client_tx, client_rx) = mpsc::channel(64);

    // 8.7.1. 进程内事件总线：显示面帧的唯一来源（设计 §5 D3）。
    //         orchestrator/reload/watch 发布，每个 Chat 连接独立订阅。
    let bus = Arc::new(visp_daemon::bus::EventBus::new());

    // 8.7.2. hook 运行时接线（设计 §5 D13）：零生效规则 → None（不订阅、零开销）；
    //         有规则 → 订阅总线（Frame 经 hook_map 映射后派发），同一运行时在下方
    //         作为关停 drain 宿主注入 service。订阅先于 orchestrator 启动，避免丢早期帧。
    let hook_trust_store = visp_config::HookTrustStore::load();
    let hook_runtime =
        visp_daemon::hook_runtime::setup_hook_runtime(&config.hooks, &cwd, &hook_trust_store, &bus);

    // 8.7.5. Register agent tools from AgentRegistry (skip in single-agent mode)
    let agent_registry_snapshot = agent_registry.load_full();
    register_agent_tools(&tool_registry, &agent_registry_snapshot, Some(&global_tx))
        .map_err(|e| format!("register agent tools: {e}"))?;

    // 8.8. Create and start Orchestrator
    let mut orchestrator = Orchestrator::new(
        cancel_rx,
        global_rx,
        global_tx.clone(),
        client_rx,
        session_mgr.clone(),
        agent_registry.clone(),
        tool_registry.clone(),
        rule_engine.clone(),
        agent_config.clone(),
        context_trimmer.clone(),
        Arc::new(config.clone()),
        providers,
        bus.clone(),
    );
    tokio::spawn(async move {
        orchestrator.run().await;
    });

    // 8.9. 共享 reload 核心：显式 `/reload` 与后续自动文件监听复用同一实例
    //      （设计 §5.5；project root 固定为启动时 cwd，agent 目录每次重载重算）。
    let reload_core = Arc::new(
        visp_daemon::reload::ReloadCore::new(
            rule_engine.clone(),
            tool_registry.clone(),
            agent_registry.clone(),
            builtin_overrides.clone(),
            Some(global_tx.clone()),
            cwd.clone(),
        )
        // 通知发布到事件总线（设计 §5 D3）。
        .with_bus(bus.clone()),
    );

    // 9. Create shared pending_queries (daemon-level, shared between WS connections)
    let pending_queries: http::PendingQueries =
        Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));

    // 9.0. Create shared pending_captures (capture_game_preview 截图回传)
    let pending_captures: http::PendingCaptures =
        Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));

    // 9.1. Create EventHub：总线显示域帧桥接到 HTTP/WS 事件流。
    //      orchestrator/reload/watch 均发布到总线，这里订阅总线并把 Frame 转投
    //      EventHub 的输入通道，供 WS 订阅者消费（gRPC 走各自 bus 订阅）。
    let (hub_tx, hub_rx) = mpsc::channel::<visp_core::agent::AgentEventFrame>(256);
    {
        let bus_bridge = bus.clone();
        tokio::spawn(async move {
            let mut rx = bus_bridge.subscribe();
            loop {
                match rx.recv().await {
                    Ok(envelope) => {
                        if let visp_core::BusEvent::Frame(frame) = envelope.event
                            && hub_tx.send(frame).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                }
            }
        });
    }
    let event_hub =
        http::event_hub::EventHub::new(hub_rx, pending_queries.clone(), pending_captures.clone());

    // 9.2. Assemble gRPC service
    let mcp_shutdown = mcp_manager.clone();
    // 优雅关停管道（设计 D13）：Shutdown RPC 经此 Notify 唤醒 main；hook 有界
    // drain 宿主：有 hook 规则时为真实执行器（8.7.2 接线），否则维持空实现。
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    let hook_drain: Arc<dyn crate::shutdown::HookDrainHost> = match &hook_runtime {
        Some(runtime) => runtime.clone(),
        None => Arc::new(crate::shutdown::NoopHookDrain),
    };
    // 只读统计来源（GetHookStats）：与 drain 宿主同一运行时；无运行时为全零实现。
    let hook_stats: Arc<dyn visp_daemon::hook_runtime::HookStatsSource> = match &hook_runtime {
        Some(runtime) => runtime.clone(),
        None => Arc::new(visp_daemon::hook_runtime::NoopHookStats),
    };
    let service = CoderDaemonService::new(
        model_configs.clone(),
        tool_registry,
        rule_engine,
        reload_core.clone(),
        session_mgr.clone(),
        agent_config,
        Arc::new(config.clone()),
        context_trimmer,
        mcp_manager,
        available_models.clone(),
        cancel_tx.clone(),
        bus.clone(),
        client_tx.clone(),
        shutdown_notify.clone(),
        hook_drain,
        hook_stats,
    )
    .inspect_err(|error| {
        // The desktop launcher redirects release stdout/stderr to a log file.
        // Persist the actionable startup error so it can show the user what
        // needs fixing instead of only reporting an exit code.
        if let Some(err_file) = visp_config::path::startup_error_file() {
            let _ = std::fs::write(&err_file, error);
        }
    })?;

    // 9.5. 挂载自动文件监听（设计 §5.6 生命周期）：service 组装完成后、gRPC server
    //      启动前。开关由 daemon.toml 的 [daemon].filewatcher 控制，重启生效
    //      （设计 §7 决策 12）；关闭即自动热重载的唯一回滚入口（设计 §9）。
    let global_config_dir = visp_config::path::global_config_dir();
    let file_watcher = visp_daemon::watch::start_file_watcher(
        config.daemon.filewatcher,
        &cwd,
        global_config_dir.as_deref(),
        Arc::new(visp_daemon::watch::CoreReloadExecutor::new(
            reload_core.clone(),
        )),
        // 细则 5 降级通知发布到事件总线（与 reload 通知同一来源）。
        Some(bus.clone()),
    )
    .await;

    // 9.3. Build AppState for HTTP/WS server
    let default_llm_config_extra = {
        let mut extra = std::collections::HashMap::new();
        if let Some(budget) = config.llm.thinking_budget_tokens {
            extra.insert("thinking_budget_tokens".to_string(), budget.to_string());
        }
        extra
    };

    let app_state = http::AppState {
        session_mgr,
        client_tx,
        cancel_tx,
        event_hub,
        pending_queries,
        pending_captures,
        model_configs: Arc::new(model_configs),
        available_models: Arc::new(available_models),
        model_config_keys: Arc::new(model_keys),
        default_llm_config_extra: Arc::new(default_llm_config_extra),
        codegraphs: <_>::default(),
        start_time: std::time::Instant::now(),
        mcp_manager: mcp_shutdown.clone(),
        publish_upload_url: config.publish.upload_url.clone(),
        ggp_base_url: config.ggp.base_url.clone(),
        ggp_timeout_secs: config.ggp.timeout_secs,
        ggp_cache_secs: config.ggp.cache_secs,
        update_cache: Arc::new(Mutex::new(None)),
        test_results: test_results_store,
        js_errors: js_errors_store,
    };

    // 10. Start gRPC server
    let addr = config.daemon.listen_addr.clone();
    let server_handle = tokio::spawn(async move {
        if let Err(e) = server::start_server(&addr, service).await {
            tracing::error!("grpc server error: {e}");
        }
    });

    // 10.1. Start HTTP/WS server
    let http_addr = config.daemon.http_listen_addr.clone();
    let http_handle = tokio::spawn(async move {
        if let Err(e) = http::start_http_server(app_state, &http_addr).await {
            tracing::error!("http server error: {e}");
        }
    });

    // 11.0. ppid 监听（cherry-pick e80b69a2）：作为 desktop 子进程启动时，父进程
    //       退出后守护进程会被孤儿化，应主动触发统一关停路径，避免后台残留。
    let ppid = std::os::unix::process::parent_id();
    let orphan_notify = shutdown_notify.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
            // 父 PID 变化（被 init/launchd 收养）说明原父进程已退出。
            let current_ppid = std::os::unix::process::parent_id();
            if current_ppid != ppid {
                tracing::info!(
                    old_ppid = ppid,
                    new_ppid = current_ppid,
                    "parent process exited, shutting down daemon"
                );
                orphan_notify.notify_one();
                return;
            }
        }
    });

    // 11. 等待关停信号：Ctrl+C / Shutdown RPC（shutdown_notify）/ SIGTERM
    //     三者走同一清理路径（设计 D13）。
    let trigger = crate::shutdown::wait_for_shutdown(&shutdown_notify).await?;
    tracing::info!(?trigger, "shutdown signal received, stopping server");

    // 12. 进程级清理：停 watcher → 关 MCP → abort server（三入口共用）。
    crate::shutdown::run_shutdown_cleanup(file_watcher, mcp_shutdown, &server_handle).await;
    http_handle.abort();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use visp_core::agent_definition::{AgentDefinition, AgentMode};

    fn make_agent(name: &str, mode: AgentMode) -> AgentDefinition {
        AgentDefinition {
            name: name.to_string(),
            description: format!("Agent {name}"),
            mode,
            model: None,
            temperature: None,
            steps: None,
            permission: vec![],
            allowed_sub_agents: Vec::new(),
            system_prompt: String::new(),
        }
    }

    fn make_registry(subagent_names: &[&str]) -> AgentRegistry {
        let mut registry = AgentRegistry::new();
        for name in subagent_names {
            registry
                .register(make_agent(name, AgentMode::Subagent))
                .unwrap();
        }
        // Also register a primary agent to verify it's not included
        registry
            .register(make_agent("primary", AgentMode::Primary))
            .unwrap();
        registry
    }

    #[test]
    fn test_agent_tools_registered_from_registry() {
        let registry = make_registry(&["fixer", "explorer"]);
        let tool_registry = ToolRegistry::new();
        let (tx, _rx) = mpsc::channel::<Envelope>(16);

        let result = register_agent_tools(&tool_registry, &registry, Some(&tx));
        assert!(result.is_ok());

        let defs = tool_registry.definitions();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"fixer"));
        assert!(names.contains(&"explorer"));
        // Primary agent should NOT be registered
        assert!(!names.contains(&"primary"));
    }

    #[test]
    fn test_agent_tools_not_registered_in_single_agent_mode() {
        let registry = make_registry(&["fixer", "explorer"]);
        let tool_registry = ToolRegistry::new();

        // global_tx is None → single agent mode
        let result = register_agent_tools(&tool_registry, &registry, None);
        assert!(result.is_ok());

        let defs = tool_registry.definitions();
        assert!(
            defs.is_empty(),
            "No agent tools should be registered in single-agent mode"
        );
    }

    #[test]
    fn test_agent_tool_names_match_agent_definition() {
        let registry = make_registry(&["fixer", "explorer", "designer"]);
        let tool_registry = ToolRegistry::new();
        let (tx, _rx) = mpsc::channel::<Envelope>(16);

        let result = register_agent_tools(&tool_registry, &registry, Some(&tx));
        assert!(result.is_ok());

        let defs = tool_registry.definitions();
        for def in &defs {
            // Each registered tool name should match an agent definition name
            let agent = registry.get(&def.name);
            assert!(
                agent.is_some(),
                "Tool '{}' should have a matching AgentDefinition",
                def.name
            );
            assert_eq!(
                agent.unwrap().name,
                def.name,
                "Tool name should match AgentDefinition.name"
            );
        }
        // Verify tool_type for all registered tools
        for def in &defs {
            let tool = tool_registry.get(&def.name).unwrap();
            assert_eq!(
                tool.tool_type(),
                visp_core::tool::ToolType::Agent,
                "Agent tool '{}' should have ToolType::Agent",
                def.name
            );
        }
    }
    #[test]
    fn test_parse_config_dir_arg() {
        let args = vec![
            "visp-daemon".to_string(),
            "--config-dir".to_string(),
            "/custom/dir".to_string(),
        ];
        assert_eq!(
            parse_config_dir_from(&args),
            Some("/custom/dir".to_string())
        );
    }

    #[test]
    fn test_parse_config_dir_missing_value() {
        let args = vec!["visp-daemon".to_string(), "--config-dir".to_string()];
        assert_eq!(parse_config_dir_from(&args), None);
    }

    #[test]
    fn test_parse_config_dir_absent() {
        let args = vec!["visp-daemon".to_string()];
        assert_eq!(parse_config_dir_from(&args), None);
    }

    #[test]
    fn test_parse_config_dir_with_other_flags() {
        let args = vec![
            "visp-daemon".to_string(),
            "--http-addr".to_string(),
            "0.0.0.0:9090".to_string(),
            "--config-dir".to_string(),
            "/custom/dir".to_string(),
            "config.toml".to_string(),
        ];
        assert_eq!(
            parse_config_dir_from(&args),
            Some("/custom/dir".to_string())
        );
    }

    #[test]
    fn test_parse_http_addr_arg() {
        let args = vec![
            "visp-daemon".to_string(),
            "--http-addr".to_string(),
            "127.0.0.1:8080".to_string(),
        ];
        assert_eq!(
            parse_http_addr_from(&args),
            Some("127.0.0.1:8080".to_string())
        );
    }

    #[test]
    fn test_parse_http_addr_missing_value() {
        let args = vec!["visp-daemon".to_string(), "--http-addr".to_string()];
        assert_eq!(parse_http_addr_from(&args), None);
    }

    #[test]
    fn test_parse_http_addr_absent() {
        let args = vec!["visp-daemon".to_string()];
        assert_eq!(parse_http_addr_from(&args), None);
    }

    #[test]
    fn test_parse_http_addr_with_config_path() {
        // Config path before the flag
        let args = vec![
            "visp-daemon".to_string(),
            "config.toml".to_string(),
            "--http-addr".to_string(),
            "0.0.0.0:9090".to_string(),
        ];
        assert_eq!(
            parse_http_addr_from(&args),
            Some("0.0.0.0:9090".to_string())
        );

        // Config path after the flag
        let args = vec![
            "visp-daemon".to_string(),
            "--http-addr".to_string(),
            "0.0.0.0:9090".to_string(),
            "config.toml".to_string(),
        ];
        assert_eq!(
            parse_http_addr_from(&args),
            Some("0.0.0.0:9090".to_string())
        );

        // Config path only, no flag
        let args = vec!["visp-daemon".to_string(), "config.toml".to_string()];
        assert_eq!(parse_http_addr_from(&args), None);
    }
}
