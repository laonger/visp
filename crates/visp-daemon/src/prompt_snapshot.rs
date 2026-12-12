//! Prompt 快照捕获与持久化（旁路观测）。
//!
//! 从 daemon 当前装配的组件（tool registry / rule engine / agent appendix）
//! 重建「即将发送给 LLM 的 system 部分」并写入 `prompt_snapshot` 表，供后续
//! 一致性校验与调试使用。纯旁路：本模块只做组装与一次 upsert，错误通过
//! `anyhow::Result` 上抛，由调用方决定是否 `warn`，绝不影响主流程。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use futures::StreamExt;
use futures::future::BoxFuture;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use visp_agent::orchestrator::build_agent_prompt_appendix;
use visp_config::{DaemonConfig, LlmConfig, LlmModelConfig};
use visp_core::agent::AgentKind;
use visp_core::agent_registry::AgentRegistry;
use visp_core::context::ContextTrimmer;
use visp_core::message::Message;
use visp_core::prompt_snapshot::build_system_snapshot;
use visp_core::provider::{ChatEvent, LlmProvider};
use visp_core::rules::RuleEngine;
use visp_core::tool_registry::ToolRegistry;
use visp_db::{PromptSnapshotRecord, SqliteSessionStore, UpsertOutcome};

use crate::reload::ReloadCore;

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
    /// 用于探测 prompt token 数的 provider；`None` 时快照的 `tokens` 记为 NULL。
    pub provider: Option<Arc<dyn LlmProvider>>,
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

    let prompt_text = assemble_prompt_text(&snapshot.system_content, &snapshot.tools_json);
    let hash = sha256_hex(&prompt_text);

    // cwd 使用与真实请求一致的项目目录字符串表示。
    let cwd = deps.working_dir.to_string_lossy().into_owned();

    // tokens 由 `capture_and_upsert` 通过一次探测 LLM 调用补齐；
    // 组装阶段先留空，避免本函数依赖 provider。
    PromptSnapshotRecord::new(
        provider_key(llm),
        llm.model.clone(),
        cwd,
        prompt_text,
        hash,
        None,
    )
}

/// 把 system prompt 与 tool 列表拼接成一次请求实际发送的完整文本。
///
/// `system_content` 已含 tool guide（工具名/分类），`tools_json` 是随请求发送的
/// 完整工具定义；两者直接串联后整体做 hash，工具描述/参数变化同样会触发更新。
pub fn assemble_prompt_text(system_content: &str, tools_json: &str) -> String {
    if tools_json.is_empty() {
        system_content.to_string()
    } else {
        format!("{system_content}{tools_json}")
    }
}

/// 快照 key 的 provider 口径：`LlmConfig.provider` 未配置时落为 `"default"`
/// （与本仓库展示/日志层的缺省口径一致），避免空字符串作为 key。
fn provider_key(llm: &LlmConfig) -> String {
    llm.provider
        .clone()
        .unwrap_or_else(|| "default".to_string())
}

/// 捕获当前 system prompt 快照并按 `(provider, model, cwd)` upsert。
///
/// 流程：
/// 1. 组装快照文本与 hash；
/// 2. 已存在且 hash 相同 → 直接返回 [`UpsertOutcome::Unchanged`]（不发 LLM 请求）；
/// 3. 否则用一次最小探测调用取 `input_tokens` 写入 `tokens` 列；
///    未配置 provider / 探测失败仅 `warn`，`tokens` 记为 NULL。
///
/// 失败语义：任一环节失败均以 `Err` 返回，由调用方记录 `warn` 后继续主流程。
pub async fn capture_and_upsert(
    deps: &SnapshotDeps,
    llm: &LlmConfig,
) -> anyhow::Result<UpsertOutcome> {
    let mut record = build_record(deps, llm);

    // 内容未变时直接短路：既不重复写库，也不发起探测 LLM 调用。
    let existing = deps
        .store
        .get_prompt_snapshot(&record.provider, &record.model, &record.cwd)
        .context("load existing prompt snapshot")?;
    if let Some(existing) = &existing {
        if existing.hash == record.hash {
            return Ok(UpsertOutcome::Unchanged);
        }
        // hash 变化时输出局部 diff（截断），方便定位是哪一段 prompt 变了。
        if !existing.prompt_text.is_empty() {
            tracing::warn!(
                provider = %record.provider,
                model = %record.model,
                cwd = %record.cwd,
                "prompt snapshot changed:\n{}",
                prompt_diff(&existing.prompt_text, &record.prompt_text)
            );
        }
    }

    if let Some(provider) = &deps.provider {
        match estimate_prompt_tokens(provider, llm, &record.prompt_text).await {
            Ok(tokens) => record.tokens = Some(i64::from(tokens)),
            Err(error) => tracing::warn!(
                %error,
                model = %llm.model,
                "failed to estimate prompt tokens; recording NULL"
            ),
        }
    }

    deps.store
        .upsert_prompt_snapshot(&record)
        .context("upsert prompt snapshot")
}

/// 单次日志 diff 的行数 / 字符上限（避免刷屏）。
const DIFF_MAX_LINES: usize = 120;
const DIFF_MAX_CHARS: usize = 8_000;

/// 生成两份快照文本的局部 diff：裁掉公共前缀/后缀行，只展示变化区间。
///
/// 输出为 `- 旧行` / `+ 新行` 行列表，超出行数或字符上限时截断并标注。
fn prompt_diff(old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];

    let mut out = String::new();
    let _ = writeln!(
        out,
        "@@ -{},{old_mid_count} +{},{new_mid_count} @@",
        prefix + 1,
        prefix + 1,
        old_mid_count = old_mid.len(),
        new_mid_count = new_mid.len(),
    );

    let total = old_mid.len() + new_mid.len();
    let mut truncated = total > DIFF_MAX_LINES;
    for line in old_mid
        .iter()
        .map(|l| ('-', *l))
        .chain(new_mid.iter().map(|l| ('+', *l)))
        .take(DIFF_MAX_LINES)
    {
        if out.len() >= DIFF_MAX_CHARS {
            truncated = true;
            break;
        }
        let _ = writeln!(out, "{} {}", line.0, line.1);
    }
    if truncated {
        let _ = writeln!(out, "... (diff truncated)");
    }
    out
}

/// 探针请求的用户消息（固定最小输入，只关心 usage 中的 input_tokens）。
const PROBE_USER_MESSAGE: &str = "1+1=?";

/// 单次探针调用的超时（旁路观测，不能长时间挂起 reload / ConfigUpdate）。
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// 通过一次最小 LLM 调用探测 `prompt_text` 的 input token 数。
///
/// `messages = [system(prompt_text), user("1+1=?")]`，`tools` 为空；取流中
/// 最后一个 [`ChatEvent::UsageInfo`] 的 `input_tokens`。无 usage / 调用失败 /
/// 超时均返回 `Err`。
pub async fn estimate_prompt_tokens(
    provider: &Arc<dyn LlmProvider>,
    llm: &LlmConfig,
    prompt_text: &str,
) -> anyhow::Result<u32> {
    let messages = [
        Message::system(prompt_text),
        Message::user(PROBE_USER_MESSAGE),
    ];
    let cancel = CancellationToken::new();

    let probe = async {
        let mut stream = provider
            .chat_stream(&messages, &[], llm, &cancel)
            .await
            .context("probe LLM call")?;
        let mut input_tokens = None;
        while let Some(event) = stream.next().await {
            match event.context("probe LLM stream")? {
                ChatEvent::UsageInfo {
                    input_tokens: tokens,
                    ..
                } => input_tokens = Some(tokens),
                ChatEvent::Done => break,
                _ => {}
            }
        }
        input_tokens.context("probe LLM call returned no usage info")
    };

    tokio::time::timeout(PROBE_TIMEOUT, probe)
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "probe LLM call timed out after {}s",
                PROBE_TIMEOUT.as_secs()
            )
        })?
}

/// 按 `LlmConfig` 反查 daemon 模型配置并构造探测用 provider。
///
/// 匹配口径：
/// 1. `llm.model_key`（`{provider}/{name}`）命中 `LlmModelConfig::matches_key`；
/// 2. 回退到 provider（或 protocol）+ model 组合匹配。
///
/// 找不到配置或工厂构造失败均返回 `None`（调用方记 `warn`，`tokens` 记为 NULL）。
pub fn resolve_snapshot_provider(
    daemon_config: &DaemonConfig,
    llm: &LlmConfig,
) -> Option<Arc<dyn LlmProvider>> {
    let model_config = find_model_config(daemon_config, llm)?;
    match visp_llm::factory::create_llm_provider(&model_config) {
        Ok(provider) => Some(provider),
        Err(error) => {
            tracing::warn!(
                model_key = %model_config.key(),
                %error,
                "failed to create provider for prompt token estimate"
            );
            None
        }
    }
}

/// 按 `(provider, model, cwd)` 从 prompt 快照表读取 system 段真实 token 数。
///
/// 压缩触发与 `AgentLoopContext::system_tokens_override` 注入都使用该值；
/// 行缺失、`tokens` 为 NULL 或负值时返回 `None`（调用方回退估算）。
pub fn snapshot_estimated_tokens(
    store: &SqliteSessionStore,
    llm: &LlmConfig,
    working_dir: &Path,
) -> Option<u64> {
    let provider = provider_key(llm);
    let cwd = working_dir.to_string_lossy();
    store
        .get_prompt_snapshot(&provider, &llm.model, &cwd)
        .ok()
        .flatten()
        .and_then(|record| record.tokens)
        .and_then(|tokens| u64::try_from(tokens).ok())
}

/// 依据 `model_key` 或 provider+model 找到 daemon 模型配置。
fn find_model_config(daemon_config: &DaemonConfig, llm: &LlmConfig) -> Option<LlmModelConfig> {
    if let Some(model_key) = &llm.model_key
        && let Some(model_config) = daemon_config
            .llm
            .models
            .iter()
            .find(|mc| mc.matches_key(model_key))
    {
        return Some(model_config.clone());
    }

    let provider = llm.provider.as_deref()?;
    daemon_config
        .llm
        .models
        .iter()
        .find(|mc| {
            let mc_provider = mc.provider.as_deref().unwrap_or(&mc.protocol);
            (mc_provider.eq_ignore_ascii_case(provider)
                || mc.protocol.eq_ignore_ascii_case(provider))
                && mc.model == llm.model
        })
        .cloned()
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

impl SnapshotDeps {
    /// 从 daemon 组件直接组装依赖（main.rs / service.rs / reload 共用）。
    ///
    /// `max_context_tokens` / `output_tokens` 取自 `llm`，与真实请求一致；
    /// 快照 history 为空，trimmer 不参与裁剪，故不记录 daemon 的 trimmer。
    /// `provider` 为探测 token 数所用（测试可注入 mock；`None` 时 `tokens` 为 NULL）。
    #[allow(clippy::too_many_arguments)]
    pub fn from_config(
        store: Arc<SqliteSessionStore>,
        tool_registry: Arc<ToolRegistry>,
        rule_engine: Arc<RuleEngine>,
        agent_registry: &AgentRegistry,
        working_dir: &Path,
        llm: &LlmConfig,
        provider: Option<Arc<dyn LlmProvider>>,
    ) -> Self {
        Self {
            tool_registry,
            rule_engine,
            agent_appendix: build_agent_appendix(agent_registry),
            store,
            working_dir: working_dir.to_path_buf(),
            agent_kind: AgentKind::Primary,
            max_context_tokens: llm.max_context_tokens,
            output_tokens: llm.max_output_tokens,
            trimmer: None,
            provider,
        }
    }
}

/// 从 daemon 组件直接组装依赖并捕获快照（测试与 reload 重捕共用的 await 版本）。
#[allow(clippy::too_many_arguments)]
pub async fn capture_for_config(
    store: Arc<SqliteSessionStore>,
    tool_registry: Arc<ToolRegistry>,
    rule_engine: Arc<RuleEngine>,
    agent_registry: &AgentRegistry,
    working_dir: &Path,
    llm: &LlmConfig,
    provider: Option<Arc<dyn LlmProvider>>,
) -> anyhow::Result<UpsertOutcome> {
    let deps = SnapshotDeps::from_config(
        store,
        tool_registry,
        rule_engine,
        agent_registry,
        working_dir,
        llm,
        provider,
    );
    capture_and_upsert(&deps, llm).await
}

/// 在后台任务中捕获一份快照（fire-and-forget），返回可等待的句柄。
///
/// daemon 路径（启动 / `ConfigUpdate` / reload 钩子）drop 返回的句柄即可 detach，
/// 不再阻塞主流程；测试可 `.await` 句柄等待捕获完成，保持确定性。
///
/// 捕获受 `tracker` 的共享捕获锁串行化（见 [`CaptureLock`]）。成功时把
/// `(working_dir, llm)` 登记进 tracker 供 reload 后重捕；失败仅 `warn`。
/// 任务 panic 只会以 `JoinError` 形式暴露给等待方，daemon 路径丢弃句柄即天然隔离。
pub fn spawn_snapshot_capture(
    deps: SnapshotDeps,
    llm: LlmConfig,
    tracker: Arc<SnapshotTracker>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let lock = tracker.capture_lock();
        let _guard = lock.lock().await;
        match capture_and_upsert(&deps, &llm).await {
            Ok(outcome) => {
                tracing::debug!(
                    ?outcome,
                    cwd = %deps.working_dir.display(),
                    model = %llm.model,
                    "prompt snapshot captured in background"
                );
                tracker.register(&deps.working_dir, &llm);
            }
            Err(error) => tracing::warn!(
                %error,
                cwd = %deps.working_dir.display(),
                model = %llm.model,
                "failed to capture prompt snapshot in background"
            ),
        }
    })
}

/// 共享捕获锁：序列化并发快照捕获（快速连续 reload / ConfigUpdate / 启动）。
///
/// 一次捕获包含一次探测 LLM 调用（最长 30s），并发捕获互相叠加只会放大延迟；
/// 锁保证同一时刻只有一份捕获在跑。
pub type CaptureLock = Arc<tokio::sync::Mutex<()>>;

/// 新建一把捕获锁。
pub fn new_capture_lock() -> CaptureLock {
    Arc::new(tokio::sync::Mutex::new(()))
}

/// 需要持续跟踪的 `(cwd, LlmConfig)` 集合。
///
/// reload 后重捕快照时无法从 session 反推所有「已捕获过的配置」，
/// 故由启动捕获与 `ConfigUpdate` 捕获在成功时登记，reload 钩子遍历重捕。
/// key 与快照表一致：`(provider, model, cwd)`，同 key 以最新配置覆盖。
pub struct SnapshotTracker {
    entries: Mutex<HashMap<(String, String, String), LlmConfig>>,
    /// 跨所有捕获路径共享的串行化锁（见 [`CaptureLock`]）。
    capture_lock: CaptureLock,
}

impl Default for SnapshotTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotTracker {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            capture_lock: new_capture_lock(),
        }
    }

    /// 共享捕获锁（`spawn_snapshot_capture` / reload 重捕据此串行化）。
    pub fn capture_lock(&self) -> CaptureLock {
        self.capture_lock.clone()
    }

    /// 登记一份配置；同 `(provider, model, cwd)` 覆盖旧值。
    pub fn register(&self, working_dir: &Path, llm: &LlmConfig) {
        let key = (
            provider_key(llm),
            llm.model.clone(),
            working_dir.to_string_lossy().into_owned(),
        );
        // 锁中毒也继续使用内部数据（钩子 panic 不应让 tracker 失效）。
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.insert(key, llm.clone());
    }

    /// 去重后的 `(cwd, LlmConfig)` 快照，按 key 排序保证确定性。
    pub fn iter(&self) -> Vec<(PathBuf, LlmConfig)> {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut items: Vec<((String, String, String), LlmConfig)> = entries
            .iter()
            .map(|(key, llm)| (key.clone(), llm.clone()))
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
            .into_iter()
            .map(|(key, llm)| (PathBuf::from(key.2), llm))
            .collect()
    }
}

/// 给 reload 核心装配「重捕所有已跟踪配置」的旁路钩子。
///
/// 与 `main.rs` 的装配完全一致；抽成函数以便测试复用。钩子只在 reload
/// 真正产生变更时被调用（见 `ReloadCore::execute_domains`），且
/// memory 驱动无持久化目标时跳过；任何失败只 `warn`。
pub fn install_snapshot_hook(
    core: ReloadCore,
    tracker: Arc<SnapshotTracker>,
    daemon_config: Arc<DaemonConfig>,
) -> ReloadCore {
    core.with_snapshot_hook(Arc::new(
        move |rule_engine: &Arc<RuleEngine>,
              tool_registry: &Arc<ToolRegistry>,
              agent_registry: &Arc<AgentRegistry>|
              -> BoxFuture<'_, ()> {
            // clone 进 task，避免钩子返回的 future 借用调用方栈帧。
            let tracker = tracker.clone();
            let daemon_config = daemon_config.clone();
            let rule_engine = rule_engine.clone();
            let tool_registry = tool_registry.clone();
            let agent_registry = agent_registry.clone();
            Box::pin(async move {
                recapture_tracked(
                    &tracker,
                    &daemon_config,
                    &rule_engine,
                    &tool_registry,
                    &agent_registry,
                )
                .await;
            })
        },
    ))
}

/// reload 后重捕所有已跟踪配置的快照（旁路；失败仅 `warn`）。
async fn recapture_tracked(
    tracker: &SnapshotTracker,
    daemon_config: &DaemonConfig,
    rule_engine: &Arc<RuleEngine>,
    tool_registry: &Arc<ToolRegistry>,
    agent_registry: &AgentRegistry,
) {
    if daemon_config.storage.driver != "sqlite" {
        return;
    }
    // 与启动 / ConfigUpdate 捕获共用同一把锁：快速连续 reload 时不会叠加探测调用。
    let lock = tracker.capture_lock();
    for (cwd, llm) in tracker.iter() {
        let store = match SqliteSessionStore::open(&daemon_config.storage.path) {
            Ok(store) => store,
            Err(error) => {
                tracing::warn!(
                    %error,
                    cwd = %cwd.display(),
                    "skip prompt snapshot after reload: open store failed"
                );
                continue;
            }
        };
        let provider = resolve_snapshot_provider(daemon_config, &llm);
        if provider.is_none() {
            tracing::warn!(
                model = %llm.model,
                cwd = %cwd.display(),
                "no provider resolved for prompt snapshot; tokens will be NULL"
            );
        }
        let outcome = {
            let _guard = lock.lock().await;
            capture_for_config(
                Arc::new(store),
                tool_registry.clone(),
                rule_engine.clone(),
                agent_registry,
                &cwd,
                &llm,
                provider,
            )
            .await
        };
        match outcome {
            Ok(outcome) => tracing::debug!(
                ?outcome,
                cwd = %cwd.display(),
                model = %llm.model,
                "prompt snapshot recaptured after reload"
            ),
            Err(error) => tracing::warn!(
                %error,
                cwd = %cwd.display(),
                "failed to capture prompt snapshot after reload"
            ),
        }
    }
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
