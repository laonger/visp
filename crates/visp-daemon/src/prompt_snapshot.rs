//! Prompt 快照捕获与持久化（旁路观测）。
//!
//! 从 daemon 当前装配的组件（tool registry / rule engine / agent appendix）
//! 重建「即将发送给 LLM 的 system 部分」并写入 `prompt_snapshot` 表，供后续
//! 一致性校验与调试使用。纯旁路：本模块只做组装与一次 upsert，错误通过
//! `anyhow::Result` 上抛，由调用方决定是否 `warn`，绝不影响主流程。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use sha2::{Digest, Sha256};
use visp_agent::orchestrator::build_agent_prompt_appendix;
use visp_config::LlmConfig;
use visp_core::agent::AgentKind;
use visp_core::agent_registry::AgentRegistry;
use visp_core::context::ContextTrimmer;
use visp_core::prompt_snapshot::build_system_snapshot;
use visp_core::rules::RuleEngine;
use visp_core::tool_registry::ToolRegistry;
use visp_db::{PromptSnapshotRecord, SqliteSessionStore, UpsertOutcome};

/// 捕获一份 prompt 快照所需的 daemon 侧依赖。
///
/// 字段均取自 daemon 现有组件（`CoderDaemonService` 的 tool_registry /
/// rule_engine / context_trimmer / daemon_config 等），本模块不自行构造。
#[derive(Clone)]
pub struct SnapshotDeps {
    /// 当前工具注册表（决定 tools_json 与 system 中的 tool guide）。
    pub tool_registry: Arc<ToolRegistry>,
    /// 当前规则引擎（`get_active_rules()` 返回已生效规则拼接串）。
    pub rule_engine: Arc<RuleEngine>,
    /// 主 agent 的 prompt 追加段（`build_agent_prompt_appendix` 的结果）。
    pub agent_appendix: String,
    /// 快照持久化目标。
    pub store: Arc<SqliteSessionStore>,
    /// 项目工作目录，同时作为 base 模板加载路径与快照 key 的 cwd。
    pub working_dir: PathBuf,
    /// 主 agent 为 `Primary`；子 agent 场景由调用方覆盖。
    pub agent_kind: AgentKind,
    /// 单次请求的最大上下文 token（与真实请求对齐）。
    pub max_context_tokens: u32,
    /// 单次请求的最大输出 token（与真实请求对齐）。
    pub output_tokens: u32,
    /// 上下文裁剪器（daemon 现有 `context_trimmer`，无则为 `None`）。
    pub trimmer: Option<Arc<dyn ContextTrimmer + Send + Sync>>,
}

/// 组装快照记录（不落库，便于测试直接比对 hash / 文本）。
fn build_record(deps: &SnapshotDeps, llm: &LlmConfig) -> PromptSnapshotRecord {
    // base 模板来源与 `SessionManager::create` 创建主会话时完全同源：
    // visp-core 的 `SessionManager::create` 调
    // `visp_config::prompt::load_system_prompt_template(project_path)`
    // （项目 `.visp/system-prompt.md` → 全局 → 内置默认）。
    // 快照固定取主 agent 的 base 模板，不含 sub-agent 的 `You are agent ...` 前缀。
    let base_template = visp_config::prompt::load_system_prompt_template(&deps.working_dir);

    // 与 orchestrator 的 `append_system_prompt_template` 语义一致（段间空行）。
    let full_template = if deps.agent_appendix.is_empty() {
        base_template
    } else {
        format!("{base_template}\n\n{}", deps.agent_appendix)
    };

    let rules = deps.rule_engine.get_active_rules();
    let snapshot = build_system_snapshot(
        &full_template,
        &rules,
        &deps.tool_registry,
        &deps.working_dir,
        deps.agent_kind,
        deps.max_context_tokens,
        deps.output_tokens,
        deps.trimmer.as_ref(),
    );

    // 直接串联：`system_content` 已含 tool guide（工具名/分类），
    // `tools_json` 是随请求发送的完整工具定义；两者拼接后整体做 hash，
    // 保证工具定义（描述/参数）变化也能触发快照更新。
    let prompt_text = if snapshot.tools_json.is_empty() {
        snapshot.system_content
    } else {
        format!("{}{}", snapshot.system_content, snapshot.tools_json)
    };

    let hash = sha256_hex(&prompt_text);

    // LlmConfig.provider 是 Option；未配置时落为 "default"（与本仓库
    // 展示/日志层的缺省口径一致），避免空字符串作为 key。
    let provider = llm
        .provider
        .clone()
        .unwrap_or_else(|| "default".to_string());
    // cwd 使用与真实请求一致的项目目录字符串表示。
    let cwd = deps.working_dir.to_string_lossy().into_owned();

    // tokens 暂不估算：记录中该列可空，后续如有 tokenizer 再补齐。
    PromptSnapshotRecord::new(provider, llm.model.clone(), cwd, prompt_text, hash, None)
}

/// 捕获当前 system prompt 快照并按 `(provider, model, cwd)` upsert。
///
/// 失败语义：任一环节失败均以 `Err` 返回，由调用方记录 `warn` 后继续主流程。
pub fn capture_and_upsert(deps: &SnapshotDeps, llm: &LlmConfig) -> anyhow::Result<UpsertOutcome> {
    let record = build_record(deps, llm);
    deps.store
        .upsert_prompt_snapshot(&record)
        .context("upsert prompt snapshot")
}

/// 取主 agent 的 prompt 追加段（agent 自身 system_prompt + 委派指南）。
///
/// 主 agent 的选取口径与 `SessionManager::create` / orchestrator 一致：
/// 主会话的 `agent_name` 固定为 `"default"`；缺失时退回
/// [`AgentRegistry::default`]（首个非 Subagent）。registry 为空返回空串。
pub fn build_agent_appendix(registry: &AgentRegistry) -> String {
    match registry.get("default").or_else(|| registry.default()) {
        Some(agent_def) => build_agent_prompt_appendix(registry, agent_def),
        None => String::new(),
    }
}

/// 从 daemon 组件直接组装依赖并捕获快照（main.rs 与后续 service.rs 共用）。
///
/// `max_context_tokens` / `output_tokens` 取自 `llm`，与真实请求一致；
/// 快照 history 为空，trimmer 不参与裁剪，故不记录 daemon 的 trimmer。
#[allow(clippy::too_many_arguments)]
pub fn capture_for_config(
    store: Arc<SqliteSessionStore>,
    tool_registry: Arc<ToolRegistry>,
    rule_engine: Arc<RuleEngine>,
    agent_registry: &AgentRegistry,
    working_dir: &Path,
    llm: &LlmConfig,
) -> anyhow::Result<UpsertOutcome> {
    let deps = SnapshotDeps {
        tool_registry,
        rule_engine,
        agent_appendix: build_agent_appendix(agent_registry),
        store,
        working_dir: working_dir.to_path_buf(),
        agent_kind: AgentKind::Primary,
        max_context_tokens: llm.max_context_tokens,
        output_tokens: llm.max_output_tokens,
        trimmer: None,
    };
    capture_and_upsert(&deps, llm)
}

/// SHA-256 小写十六进制串。
fn sha256_hex(text: &str) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        // 写入 String 不会失败。
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
#[path = "prompt_snapshot_tests.rs"]
mod tests;
