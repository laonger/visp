//! 上下文压缩执行器（daemon 侧）。
//!
//! 负责把「一段历史」交给摘要模型压缩成一条 checkpoint：
//! 读取最新 checkpoint → 选择切割点 → 构建摘要输入 → 渲染模板 →
//! 调用 `LlmProvider::chat_stream`（空工具、`temperature=0`）收集到结束 →
//! 校验长度 → 写入 checkpoint。
//!
//! 本模块只做「执行」，不做触发判定（见 [`crate::compaction_trigger`]）；
//! 失败冷却由 [`CompactionGuard`] 按会话维护，状态可注入以便测试。
//!
//! 分层不变量：只有 daemon 调用 LLM；本模块不修改真实 history，只产出
//! checkpoint（发送视图的折叠由 core 的 `fold_history` 完成）。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

use visp_config::{CompactionSection, LlmConfig, SummaryTemplate};
use visp_context::compaction::{
    CutPolicy, build_summary_input, render_summary_prompt, select_cut_point,
};
use visp_core::compaction::{
    CheckpointStore, CompactionCheckpoint, CompactionPolicy, boundary_fingerprint,
};
use visp_core::message::Message;
use visp_core::provider::{ChatEvent, LlmProvider};

/// 摘要请求使用的输出语言（V1 固定中文，模板占位符 `{language}`）。
pub const SUMMARY_LANGUAGE: &str = "中文";

/// 压缩回显 system 段的首行标题（`TextDelta` 帧内使用，便于对话区识别）。
pub const SUMMARY_SYSTEM_ECHO_TITLE: &str = "── 摘要请求 · system ──";

/// 一次压缩回显的三段原始文本（不含展示标题）。
///
/// 供调用方在压缩成功后落库（`skip_context = true`，仅用于回放）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EchoTranscript {
    pub system: String,
    pub user: String,
    pub assistant: String,
}

/// 压缩回显出口：把摘要请求的 system / user / assistant 内容发到会话流。
///
/// 失败（返回 `Err`）只记录日志，**绝不**阻断压缩；调用方自行决定具体帧通道
/// （自动压缩走事件总线，手动 `/compact` 走 Chat 流 response_tx）。
#[async_trait::async_trait]
pub trait CompactionEcho: Send + Sync {
    async fn system(&self, text: &str) -> Result<(), String>;
    async fn user(&self, text: &str) -> Result<(), String>;
    async fn assistant_delta(&self, text: &str) -> Result<(), String>;
    /// assistant 摘要流结束：显示层可借此收束当前 assistant 块。
    ///
    /// 默认不做事；自动压缩实现会用一条**空** `UserMessage` 帧触发 TUI
    /// `flush_streaming`，避免摘要正文与本回合后续回复合并成同一块。
    /// 该帧不落库、不参与回放。
    async fn finish_assistant(&self) -> Result<(), String> {
        Ok(())
    }
    /// 已回显的三段文本快照（system/user 原文 + assistant 拼接正文）。
    fn transcript(&self) -> EchoTranscript;
    /// 一行 transient 状态（如「正在自动压缩…」）。
    ///
    /// 默认不做事：手动 `/compact` 等路径已有自己的状态行。
    async fn status(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }
}

/// 发送失败只记 debug，不影响压缩主流程。
pub(crate) fn log_echo_error(label: &str, result: Result<(), String>) {
    if let Err(error) = result {
        tracing::debug!(label, %error, "compaction echo send failed");
    }
}

/// 摘要模型输入占摘要模型上下文窗口的比例（`6/10`）。
const SUMMARY_INPUT_WINDOW_NUMERATOR: u64 = 6;
const SUMMARY_INPUT_WINDOW_DENOMINATOR: u64 = 10;

/// 摘要输出不合格时的最多尝试次数（含首次）。
const SUMMARY_MAX_ATTEMPTS: u32 = 2;

/// 压缩执行错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionError {
    /// 压缩功能未启用（手动入口据此回错误帧）。
    Disabled,
    /// 调用被取消令牌中止。
    Cancelled,
    /// 摘要调用超时。
    TimedOut,
    /// provider 调用或流错误。
    Provider(String),
    /// 摘要模型返回空正文（重试后仍为空）。
    EmptySummary,
    /// provider 上报的输出 token 超过 `max_summary_tokens`（重试后仍超长）。
    SummaryTooLong { tokens: u64, max: u32 },
    /// 模板渲染失败。
    Template(String),
    /// checkpoint 读写失败。
    Store(String),
    /// 无法计算边界指纹（缺少运行时 message_id）。
    NoFingerprint,
    /// 其它内部错误。
    Internal(String),
}

impl fmt::Display for CompactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => write!(f, "compaction is disabled"),
            Self::Cancelled => write!(f, "compaction was cancelled"),
            Self::TimedOut => write!(f, "compaction summary call timed out"),
            Self::Provider(message) => write!(f, "compaction provider error: {message}"),
            Self::EmptySummary => write!(f, "summary model returned an empty summary"),
            Self::SummaryTooLong { tokens, max } => {
                write!(f, "summary too long: {tokens} tokens > {max}")
            }
            Self::Template(message) => write!(f, "summary template error: {message}"),
            Self::Store(message) => write!(f, "checkpoint store error: {message}"),
            Self::NoFingerprint => write!(f, "cannot compute boundary fingerprint"),
            Self::Internal(message) => write!(f, "internal compaction error: {message}"),
        }
    }
}

impl std::error::Error for CompactionError {}

/// 一次压缩执行所需的全部输入（避免过长参数列表）。
pub struct CompactionJob<'a> {
    pub session_id: &'a str,
    /// 真实 history（只读；内部会补齐 message_id 的副本）。
    pub history: &'a [Message],
    /// 会话 LLM 配置（提供默认 model / 上下文窗口）。
    pub session_config: &'a LlmConfig,
    /// system prompt 真值 token 数；压缩目标基准与触发线同源，均相对
    /// `available`（`max_context - max_output - system_tokens`）。
    pub system_tokens: u64,
    /// 压缩策略。
    pub policy: &'a CompactionPolicy,
    /// 摘要模板。
    pub template: &'a SummaryTemplate,
    /// 摘要请求语言。
    pub language: &'a str,
    /// 取消令牌。
    pub cancel: &'a CancellationToken,
    /// 强制压缩：忽略「当前占用已低于目标」的跳过判断（手动 `/compact`）。
    pub force: bool,
}

/// 把 `[compaction]` 配置节转换为运行期策略。
pub fn policy_from_section(section: &CompactionSection) -> CompactionPolicy {
    CompactionPolicy {
        enabled: section.enabled,
        trigger_ratio: section.trigger_ratio,
        target_ratio: section.target_ratio,
        keep_recent_turns: section.keep_recent_turns,
        min_messages: section.min_messages,
        max_summary_tokens: section.max_summary_tokens,
        timeout_secs: section.timeout_secs,
        failure_cooldown_turns: section.failure_cooldown_turns,
        max_consecutive_compactions: section.max_consecutive_compactions,
        summary_provider: section.summary_provider.clone(),
        summary_model: section.summary_model.clone(),
        summary_max_context_tokens: section.summary_max_context_tokens,
    }
}

/// 可用预算（token）：`max_context − max_output − system`。
///
/// 异常配置防御：当 `max_output >= max_context`（输出预留吞掉整个窗口）时，
/// 若仍按原公式 `saturating_sub` 会把预算归零，导致触发线为 0、每个回合起点
/// 都触发压缩。此时退化为 `max_context − system`，即不扣输出预留。
pub(crate) fn available_budget(
    max_context_tokens: u32,
    max_output_tokens: u32,
    system_tokens: u64,
) -> u64 {
    let context = u64::from(max_context_tokens);
    let output = u64::from(max_output_tokens);
    if output >= context {
        context.saturating_sub(system_tokens)
    } else {
        context.saturating_sub(output).saturating_sub(system_tokens)
    }
}

/// 压缩目标线（token）：与自动触发线同基准，取 `available × target_ratio`。
///
/// `available` 已扣除 output 预留与 system prompt 真值，故压缩后的目标占用低于
/// 触发线（`available × trigger_ratio`），不会出现「压完仍越线 → 下一回合立刻
/// 再压」的重复摘要调用。
fn target_tokens_from_available(
    session_config: &LlmConfig,
    policy: &CompactionPolicy,
    system_tokens: u64,
) -> u64 {
    let available = available_budget(
        session_config.max_context_tokens,
        session_config.max_output_tokens,
        system_tokens,
    );
    if available == 0 {
        // 预算耗尽（异常配置）：退回窗口基准，避免 target=0 导致切到最前面。
        (f64::from(session_config.max_context_tokens) * f64::from(policy.target_ratio)).round()
            as u64
    } else {
        (available as f64 * f64::from(policy.target_ratio)).round() as u64
    }
}

/// 执行一次摘要压缩。
///
/// 返回：
/// - `Ok(Some(cp))`：已写入（UPSERT）checkpoint；
/// - `Ok(None)`：没有可用切割点（历史太短 / 已被前序 checkpoint 覆盖 /
///   已在目标占用以下且未强制），不写库、不调用模型；
/// - `Err(_)`：失败，**任何错误路径都不写 checkpoint**。
pub async fn run_compaction(
    job: CompactionJob<'_>,
    provider: &dyn LlmProvider,
    store: &dyn CheckpointStore,
) -> Result<Option<CompactionCheckpoint>, CompactionError> {
    run_compaction_with_echo(job, provider, store, None).await
}

/// 与 [`run_compaction`] 相同，但把摘要请求的三段内容转发到 `echo`。
///
/// `echo = None` 时行为与 [`run_compaction`] 完全一致。回显失败只记日志，
/// 不影响压缩结果与 checkpoint 写入。
pub async fn run_compaction_with_echo(
    job: CompactionJob<'_>,
    provider: &dyn LlmProvider,
    store: &dyn CheckpointStore,
    echo: Option<&dyn CompactionEcho>,
) -> Result<Option<CompactionCheckpoint>, CompactionError> {
    let CompactionJob {
        session_id,
        history,
        session_config,
        system_tokens,
        policy,
        template,
        language,
        cancel,
        force,
    } = job;

    // 持久化读回的消息没有运行时 message_id；补齐后才能计算边界指纹。
    let mut history_owned = history.to_vec();
    if history_owned.iter().any(|message| message.message_id == 0) {
        seed_message_ids(&mut history_owned);
    }
    let history = history_owned.as_slice();

    let latest = store
        .latest_checkpoint(session_id)
        .map_err(|error| CompactionError::Store(error.to_string()))?;
    let prev_up_to = latest.as_ref().map(|cp| cp.up_to_index).unwrap_or(0);
    let prev_summary = latest.as_ref().map(|cp| cp.summary.clone());

    // 摘要模型输入上限：显式窗口优先，否则跟随会话模型窗口。
    let effective_window = if policy.summary_max_context_tokens > 0 {
        policy.summary_max_context_tokens
    } else {
        u64::from(session_config.max_context_tokens)
    };
    let summary_input_limit = effective_window.saturating_mul(SUMMARY_INPUT_WINDOW_NUMERATOR)
        / SUMMARY_INPUT_WINDOW_DENOMINATOR;

    let current_tokens: u64 = history
        .iter()
        .filter(|message| !message.skip_context)
        .map(|message| u64::from(message.estimated_tokens))
        .sum();
    let target_tokens = target_tokens_from_available(session_config, policy, system_tokens);

    let cut = match select_cut_point(
        history,
        prev_up_to,
        &CutPolicy {
            keep_recent_turns: policy.keep_recent_turns,
            target_tokens,
            current_tokens,
            force,
        },
    ) {
        Some(cut) => cut,
        None => return Ok(None),
    };

    let input = build_summary_input(
        history,
        prev_summary.as_deref(),
        prev_up_to,
        cut,
        summary_input_limit,
    );
    let prompt = render_summary_prompt(
        &template.system,
        &template.user,
        &input,
        language,
        u64::from(policy.max_summary_tokens),
    )
    .map_err(|error| CompactionError::Template(error.to_string()))?;

    // 先回显 system 与 user 段（原始文本；展示标题由调用方的帧实现添加）。
    if let Some(echo) = echo {
        log_echo_error("system", echo.system(&prompt.system).await);
        log_echo_error("user", echo.user(&prompt.user).await);
    }

    let messages = [Message::system(prompt.system), Message::user(prompt.user)];
    let mut call_config = session_config.clone();
    if let Some(model) = &policy.summary_model {
        call_config.model = model.clone();
        call_config.model_key = None;
    }
    if let Some(provider_name) = &policy.summary_provider {
        call_config.provider = Some(provider_name.clone());
    }
    call_config.temperature = 0.0;

    let mut accepted: Option<(String, u64, u64)> = None;
    for attempt in 0..SUMMARY_MAX_ATTEMPTS {
        let reply = call_summary(
            provider,
            &messages,
            &call_config,
            cancel,
            policy.timeout_secs,
            echo,
        )
        .await?;
        let summary = reply.text.trim().to_string();
        // 长度校验以 provider 上报的 usage 为准；usage 缺失（0）时不校验：
        // 字节/4 估算对中文偏差较大，宁可放行也不误判。
        let summary_tokens = reply.output_tokens;

        if summary.is_empty() {
            if attempt + 1 < SUMMARY_MAX_ATTEMPTS {
                continue;
            }
            return Err(CompactionError::EmptySummary);
        }
        if summary_tokens > u64::from(policy.max_summary_tokens) {
            if attempt + 1 < SUMMARY_MAX_ATTEMPTS {
                continue;
            }
            return Err(CompactionError::SummaryTooLong {
                tokens: summary_tokens,
                max: policy.max_summary_tokens,
            });
        }
        accepted = Some((summary, reply.input_tokens, reply.output_tokens));
        // 本次摘要已被接受：发送块结束边界（显示层用于收束 assistant 块）。
        if let Some(echo) = echo {
            log_echo_error("assistant_end", echo.finish_assistant().await);
        }
        break;
    }

    let (summary, input_tokens, output_tokens) = accepted
        .ok_or_else(|| CompactionError::Internal("summary attempt loop produced none".into()))?;

    let fingerprint = boundary_fingerprint(history, cut).ok_or(CompactionError::NoFingerprint)?;

    let now = now_millis();
    let checkpoint = CompactionCheckpoint {
        session_id: session_id.to_string(),
        up_to_index: cut,
        summary,
        // `CheckpointStore` 不暴露上一行的自增主键；链式审计字段暂留空。
        prev_checkpoint_id: None,
        boundary_fingerprint: fingerprint,
        input_tokens,
        output_tokens,
        provider: policy
            .summary_provider
            .clone()
            .or_else(|| session_config.provider.clone())
            .unwrap_or_else(|| "default".to_string()),
        model: policy
            .summary_model
            .clone()
            .unwrap_or_else(|| session_config.model.clone()),
        template_version: template.version_tag(),
        created_at: now,
        updated_at: now,
    };
    store
        .insert_checkpoint(&checkpoint)
        .map_err(|error| CompactionError::Store(error.to_string()))?;

    Ok(Some(checkpoint))
}

/// 补齐历史消息的运行时 `message_id`（与 core `seed_message_ids` 同序）。
fn seed_message_ids(history: &mut [Message]) {
    let mut next = history
        .iter()
        .map(|message| message.message_id)
        .max()
        .unwrap_or(0)
        + 1;
    for message in history.iter_mut() {
        if message.message_id == 0 {
            message.message_id = next;
            next += 1;
        }
    }
}

struct SummaryReply {
    text: String,
    input_tokens: u64,
    output_tokens: u64,
}

/// 调用摘要模型并把流收集到结束（provider 无非流式接口）。
async fn call_summary(
    provider: &dyn LlmProvider,
    messages: &[Message],
    config: &LlmConfig,
    cancel: &CancellationToken,
    timeout_secs: u64,
    echo: Option<&dyn CompactionEcho>,
) -> Result<SummaryReply, CompactionError> {
    let collect = async {
        let mut stream = provider
            .chat_stream(messages, &[], config, cancel)
            .await
            .map_err(|error| CompactionError::Provider(error.to_string()))?;

        let mut text = String::new();
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;
        while let Some(event) = stream.next().await {
            match event.map_err(|error| CompactionError::Provider(error.to_string()))? {
                ChatEvent::TextDelta(delta) => {
                    text.push_str(&delta);
                    if let Some(echo) = echo {
                        log_echo_error("assistant", echo.assistant_delta(&delta).await);
                    }
                }
                ChatEvent::UsageInfo {
                    input_tokens: input,
                    output_tokens: output,
                    ..
                } => {
                    input_tokens = u64::from(input);
                    output_tokens = u64::from(output);
                }
                ChatEvent::Done => break,
                _ => {}
            }
        }
        Ok::<SummaryReply, CompactionError>(SummaryReply {
            text,
            input_tokens,
            output_tokens,
        })
    };

    let timed = async {
        if timeout_secs == 0 {
            collect.await
        } else {
            tokio::time::timeout(Duration::from_secs(timeout_secs), collect)
                .await
                .map_err(|_| CompactionError::TimedOut)?
        }
    };

    tokio::select! {
        _ = cancel.cancelled() => Err(CompactionError::Cancelled),
        result = timed => result,
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

// ── 会话级互斥 + 失败冷却 ──────────────────────────────────────────────────

/// 进程级压缩守卫（daemon 单例；内部按 session_id 隔离互斥与冷却）。
///
/// 自动触发与手动 `/compact` 共用同一实例，保证同一会话任一时刻最多一个
/// 压缩执行。放在库层，使 [`crate::turn_start_hook`] 与二进制侧的 service 能
/// 取自同一单例。
pub fn compaction_guard() -> &'static Arc<CompactionGuard> {
    static GUARD: std::sync::OnceLock<Arc<CompactionGuard>> = std::sync::OnceLock::new();
    GUARD.get_or_init(|| Arc::new(CompactionGuard::new()))
}

/// 会话级压缩守卫：互斥锁（防重入）+ 失败冷却（退避）。
///
/// 设计为可共享（`Arc`）：自动触发与手动 `/compact` 使用同一实例，
/// 保证同一会话任一时刻最多一个压缩执行。
#[derive(Default)]
pub struct CompactionGuard {
    inner: Mutex<GuardInner>,
}

#[derive(Default)]
struct GuardInner {
    locks: HashMap<String, Arc<AsyncMutex<()>>>,
    turns: HashMap<String, TurnState>,
}

#[derive(Default)]
struct TurnState {
    current_turn: u64,
    last_failure_turn: Option<u64>,
    consecutive_failures: u32,
    /// 连续自动压缩成功次数（达上限即置入冷却并清零）。
    consecutive_successes: u32,
}

/// 已持有的会话压缩锁（`drop` 即释放）。
pub struct SessionLock {
    _guard: OwnedMutexGuard<()>,
}

/// 单回合冷却判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnCheck {
    /// 本回合序号（每次自动触发判定递增）。
    pub turn: u64,
    /// 是否仍在失败冷却窗口内（`true` 时自动触发应直接跳过）。
    pub cooldown_active: bool,
}

impl CompactionGuard {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_handle(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut inner = self.inner.lock().unwrap();
        inner
            .locks
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// 尝试立即获取会话压缩锁；已被占用时返回 `None`。
    pub fn try_lock(&self, session_id: &str) -> Option<SessionLock> {
        let handle = self.lock_handle(session_id);
        match handle.try_lock_owned() {
            Ok(guard) => Some(SessionLock { _guard: guard }),
            Err(_) => None,
        }
    }

    /// 等待获取会话压缩锁。
    pub async fn lock(&self, session_id: &str) -> SessionLock {
        let handle = self.lock_handle(session_id);
        let guard = handle.lock_owned().await;
        SessionLock { _guard: guard }
    }

    /// 进入新的自动压缩回合：递增序号并按 `cooldown_turns` 判定冷却。
    pub fn begin_turn(&self, session_id: &str, cooldown_turns: u32) -> TurnCheck {
        let mut inner = self.inner.lock().unwrap();
        let state = inner.turns.entry(session_id.to_string()).or_default();
        state.current_turn = state.current_turn.saturating_add(1);
        let cooldown_active = if cooldown_turns == 0 {
            false
        } else {
            state
                .last_failure_turn
                .map(|turn| state.current_turn.saturating_sub(turn) < u64::from(cooldown_turns))
                .unwrap_or(false)
        };
        TurnCheck {
            turn: state.current_turn,
            cooldown_active,
        }
    }

    /// 记录一次压缩失败（进入冷却）。
    pub fn record_failure(&self, session_id: &str, turn: u64) {
        let mut inner = self.inner.lock().unwrap();
        let state = inner.turns.entry(session_id.to_string()).or_default();
        state.last_failure_turn = Some(turn);
        state.consecutive_failures = state.consecutive_failures.saturating_add(1);
    }

    /// 记录一次压缩成功（清空冷却）。
    pub fn record_success(&self, session_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(state) = inner.turns.get_mut(session_id) {
            state.last_failure_turn = None;
            state.consecutive_failures = 0;
        }
    }

    /// 记录一次自动压缩成功；返回是否触发连续次数上限（`true` 时本次已置入冷却）。
    ///
    /// `max_consecutive == 0` 表示不限制，只累计计数。达到上限时用本次回合号作为
    /// `last_failure_turn`，复用 [`Self::begin_turn`] 的失败冷却窗口，并把连续计数
    /// 清零——冷却结束后的成功会重新从 1 开始累计。
    pub fn record_auto_success(&self, session_id: &str, turn: u64, max_consecutive: u32) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let state = inner.turns.entry(session_id.to_string()).or_default();
        state.last_failure_turn = None;
        state.consecutive_successes = state.consecutive_successes.saturating_add(1);
        if max_consecutive > 0 && state.consecutive_successes >= max_consecutive {
            state.last_failure_turn = Some(turn);
            state.consecutive_successes = 0;
            true
        } else {
            false
        }
    }

    /// 本回合占用未越过触发线：连续成功计数清零（不触碰失败冷却状态）。
    pub fn record_below_trigger(&self, session_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(state) = inner.turns.get_mut(session_id) {
            state.consecutive_successes = 0;
        }
    }

    /// 连续成功次数（观测用）。
    pub fn consecutive_successes(&self, session_id: &str) -> u32 {
        let inner = self.inner.lock().unwrap();
        inner
            .turns
            .get(session_id)
            .map(|state| state.consecutive_successes)
            .unwrap_or(0)
    }

    /// 连续失败次数（观测用）。
    pub fn consecutive_failures(&self, session_id: &str) -> u32 {
        let inner = self.inner.lock().unwrap();
        inner
            .turns
            .get(session_id)
            .map(|state| state.consecutive_failures)
            .unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "compactor_tests.rs"]
mod tests;
