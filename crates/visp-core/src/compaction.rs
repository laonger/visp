//! 上下文压缩（compaction）的基础契约。
//!
//! 本模块只提供纯类型与纯函数：checkpoint 记录、边界指纹、摘要伪消息、
//! 折叠视图与 checkpoint 存储抽象，不涉及数据库、LLM 或任何 IO。

mod fold;
pub mod in_turn;
pub mod summary_input;
pub mod turn_cut;

pub use fold::{FoldView, fold_history, fold_history_with_turn};
pub use in_turn::{
    InTurnTriggerDecision, InTurnTriggerInput, deduct_ledger, evaluate_in_turn_trigger,
    guards_allow, occupied_tokens, segment_tokens, trigger_line, view_tokens,
};
pub use summary_input::{SummaryInput, build_summary_input, build_turn_summary_input};
pub use turn_cut::{TurnCutPolicy, select_turn_cut_point};

use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::error::SessionError;
use crate::message::{Message, Role, estimate_message_tokens, estimate_tokens};

/// 摘要伪消息的固定前缀。
pub const SUMMARY_PREFIX: &str = "以下是此前对话的结构化摘要";

/// 回合内摘要伪消息的固定前缀。
pub const TURN_SUMMARY_PREFIX: &str = "以下是本回合已完成工作的阶段性摘要";

/// 可用预算：`max_context − max_output − system_tokens`。
///
/// 回合起点压缩（daemon）与回合内压缩（core）共用同一公式，避免两处口径漂移。
///
/// 异常配置防御：当 `max_output >= max_context`（输出预留吞掉整个窗口）时，
/// 若仍按原公式 `saturating_sub` 会把预算归零，导致触发线为 0、每个回合起点
/// 都触发压缩。此时退化为 `max_context − system`，即不扣输出预留。
pub fn available_budget(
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

/// 回合内压缩的运行期策略（`[compaction.in_turn]` 配置解析结果）。
///
/// 纯数据载体，阈值校验由配置层负责。`Default` 反映**产品缺省**（`enabled = true`，
/// 与 `[compaction.in_turn]` 配置缺省一致）；生产路径由 daemon 的
/// `policy_from_section` 从 `[compaction]` 配置节构造。未装配回合内执行器时
/// 触发判定直接短路——安全空转，不报错、不折叠。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InTurnPolicy {
    /// 回合内压缩总开关。
    pub enabled: bool,
    /// 子 agent 回合（task 工具）是否同样生效。
    pub apply_to_sub_agents: bool,
    /// 占用超过 `available × trigger_ratio` 时触发。
    pub trigger_ratio: f32,
    /// iteration 号小于该值不触发。
    pub min_iteration: u32,
    /// 至少保留最近 N 个 iteration 的完整消息不折叠。
    pub keep_recent_iterations: u32,
    /// 每回合最多执行次数。
    pub max_per_turn: u32,
    /// 回合内摘要正文的 token 上限。
    pub max_summary_tokens: u32,
    /// 失败后跳过的 iteration 数。
    pub failure_cooldown_iterations: u32,
}

impl Default for InTurnPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            apply_to_sub_agents: true,
            trigger_ratio: 0.80,
            min_iteration: 3,
            keep_recent_iterations: 2,
            max_per_turn: 2,
            max_summary_tokens: 1500,
            failure_cooldown_iterations: 5,
        }
    }
}

/// 上下文压缩的运行期策略（daemon 解析 `[compaction]` 配置后的结果）。
///
/// 纯数据载体：不含 IO，也不做任何阈值校验；非法组合（如
/// `target_ratio >= trigger_ratio`）由配置层负责拦截。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompactionPolicy {
    /// 总开关
    pub enabled: bool,
    /// 占用达到该比例时触发压缩（相对 `max_context_tokens`）
    pub trigger_ratio: f32,
    /// 压缩后期望把占用降到该比例以下
    pub target_ratio: f32,
    /// 保留的最近轮次（不被摘要覆盖）
    pub keep_recent_turns: usize,
    /// 自动压缩的最小历史条数门槛（不含 `skip_context` 消息；`0` = 不设门槛）
    pub min_messages: usize,
    /// 摘要输出 token 上限
    pub max_summary_tokens: u32,
    /// 摘要 LLM 调用空闲超时（秒）：距上一个流事件（含首响应与相邻 chunk）
    /// 超过该间隔即判超时；`0` = 不设超时
    pub timeout_secs: u64,
    /// 压缩失败后的冷却轮次
    pub failure_cooldown_turns: u32,
    /// 连续自动压缩次数上限：连续成功达该次数后退避一个
    /// `failure_cooldown_turns` 周期（`0` = 不限制；手动 `/compact` 不计入）
    pub max_consecutive_compactions: u32,
    /// 摘要专用 provider（`None` = 沿用会话 provider）
    pub summary_provider: Option<String>,
    /// 摘要专用模型（`None` = 沿用会话模型）
    pub summary_model: Option<String>,
    /// 摘要模型的上下文窗口（`0` = 未知）
    pub summary_max_context_tokens: u64,
    /// 回合内压缩子策略（`[compaction.in_turn]`）。
    #[serde(default)]
    pub in_turn: InTurnPolicy,
}

impl Default for CompactionPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_ratio: 0.75,
            target_ratio: 0.30,
            keep_recent_turns: 3,
            min_messages: 6,
            max_summary_tokens: 2000,
            timeout_secs: 60,
            failure_cooldown_turns: 3,
            max_consecutive_compactions: 3,
            summary_provider: None,
            summary_model: None,
            summary_max_context_tokens: 0,
            in_turn: InTurnPolicy::default(),
        }
    }
}

/// 压缩执行错误。
///
/// 回合起点压缩（daemon）与回合内摘要执行共用同一错误类型；此处下沉到 core，
/// 以便 [`InTurnCompactor`] 在 core 中定义接口。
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
            Self::TimedOut => write!(
                f,
                "compaction summary call idle timeout (no stream chunk within timeout_secs)"
            ),
            Self::Provider(message) => write!(f, "compaction provider error: {message}"),
            Self::EmptySummary => write!(f, "summary model returned an empty summary"),
            Self::Template(message) => write!(f, "summary template error: {message}"),
            Self::Store(message) => write!(f, "checkpoint store error: {message}"),
            Self::NoFingerprint => write!(f, "cannot compute boundary fingerprint"),
            Self::Internal(message) => write!(f, "internal compaction error: {message}"),
        }
    }
}

impl std::error::Error for CompactionError {}

/// 回合内折叠结果（内存态，不落库）。
///
/// `up_to_index` 为内存 history 中的半开区间上界：`history[turn_start + 1..up_to_index)`
/// 已被本回合摘要涵盖；本回合 user 消息 `history[turn_start]` 永不在范围内。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFold {
    /// 折叠边界（0-based，半开区间）。
    pub up_to_index: usize,
    /// 回合内摘要正文。
    pub summary: String,
    /// 摘要正文的估算 token 数（组装视图时计入预算）。
    pub summary_tokens: u64,
    /// 被折叠消息的估算 token 总和（累计值，账本扣减用）。
    pub reclaimed_tokens: u64,
}

/// 回合内压缩守卫状态。
///
/// 守卫（次数/冷却）独立于折叠结果存放：首次折叠成功前 `fold` 为 `None`，
/// 但失败冷却与次数计数必须已生效。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnFoldState {
    /// 当前回合的折叠结果。
    pub fold: Option<TurnFold>,
    /// 本回合已成功折叠次数（失败不计入）。
    pub compactions_done: u32,
    /// 最近一次失败发生的 iteration 号（冷却用）。
    pub last_failure_iteration: Option<usize>,
}

/// 回合段摘要请求（core 组装，序列化规则由 visp-context 提供）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSummaryRequest {
    /// 会话 ID：模板按会话缓存（P2-22）。
    pub session_id: String,
    /// 会话项目根：模板相对路径的解析基准（P1-18）。
    pub project_root: PathBuf,
    /// 本回合 user 请求原文。
    pub turn_user_request: String,
    /// 待折叠消息的序列化文本。
    pub segment: String,
    /// 上一份回合内摘要（首次折叠为 `None`，二次折叠用于增量更新）。
    pub prev_turn_summary: Option<String>,
    /// 目标摘要 token 上限。
    pub target_tokens: u32,
}

/// 回合内摘要结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSummary {
    /// 摘要正文。
    pub text: String,
    /// 本次摘要调用的输入 token 数（仅诊断用，不持久化）。
    pub input_tokens: u64,
    /// 本次摘要调用的输出 token 数（仅诊断用，不持久化）。
    pub output_tokens: u64,
}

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
#[async_trait]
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

/// 回合内摘要执行器接口（visp-core 定义、daemon 实现注入）。
///
/// 约束：非流式、`temperature = 0`、不注入工具与项目规则；空闲超时复用
/// `[compaction] timeout_secs`（距上一个流事件超过该秒数即失败，`0` = 不设
/// 超时）；取消经 `cancel` 令牌传递，取消即失败返回。
/// 任何失败由调用方决定放弃本次折叠，不重试烧钱。
///
/// 回显出口由调用方按回合显式传入（`echo`）：它随本回合上下文存活，回合
/// 结束即随栈展开释放，不存在跨会话共享或残留清理问题。
#[async_trait]
pub trait InTurnCompactor: Send + Sync {
    /// 生成回合段摘要；`echo` 为本回合的回显出口（`None` = 不回显）。
    async fn summarize(
        &self,
        request: TurnSummaryRequest,
        cancel: &CancellationToken,
        echo: Option<&dyn CompactionEcho>,
    ) -> Result<TurnSummary, CompactionError>;
}

/// 一条上下文压缩 checkpoint。
///
/// `up_to_index` 是内存 history 中的位置序号（0-based、半开区间）：
/// `history[0..up_to_index)` 已被 `summary` 覆盖。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompactionCheckpoint {
    /// 所属会话 ID
    pub session_id: String,
    /// 覆盖边界：`history[0..up_to_index)` 已被摘要涵盖
    pub up_to_index: usize,
    /// 摘要正文（结构化 Markdown）
    pub summary: String,
    /// 上一个 checkpoint 的自增主键（构成链，审计用）
    pub prev_checkpoint_id: Option<i64>,
    /// 边界指纹，用于 resume 后校验历史是否仍与摘要对齐
    pub boundary_fingerprint: String,
    /// 本次压缩 LLM 调用的输入 token 数
    pub input_tokens: u64,
    /// 本次压缩 LLM 调用的输出 token 数
    pub output_tokens: u64,
    /// 生成摘要时使用的 provider
    pub provider: String,
    /// 生成摘要时使用的模型
    pub model: String,
    /// 生成摘要所用模板的版本标识
    pub template_version: String,
    /// 创建时间（Unix 毫秒）
    pub created_at: i64,
    /// 更新时间（Unix 毫秒；UPSERT 覆盖时刷新）
    pub updated_at: i64,
}

impl CompactionCheckpoint {
    /// 摘要正文的 token 估算值（非持久化字段，按需计算）。
    pub fn summary_tokens(&self) -> u64 {
        estimate_tokens(&self.summary) as u64
    }
}

/// checkpoint 存储抽象。
///
/// `insert_checkpoint` 必须实现 **UPSERT** 语义：同一 `(session_id, up_to_index)`
/// 再次写入时覆盖旧记录（摘要、指纹与时间戳等），避免「校验失败 → 重算」路径
/// 撞唯一约束。
pub trait CheckpointStore: Send + Sync {
    /// 返回该会话最新（`up_to_index` 最大）的 checkpoint。
    fn latest_checkpoint(
        &self,
        session_id: &str,
    ) -> Result<Option<CompactionCheckpoint>, SessionError>;

    /// 插入或覆盖一条 checkpoint（同 session_id + up_to_index 覆盖）。
    fn insert_checkpoint(&self, cp: &CompactionCheckpoint) -> Result<(), SessionError>;

    /// 按 `up_to_index` 升序列出该会话的全部 checkpoint。
    fn list_checkpoints(&self, session_id: &str)
    -> Result<Vec<CompactionCheckpoint>, SessionError>;
}

/// 计算 `history[cut]` 处的边界指纹。
///
/// 以边界前一条消息（`cut - 1`）为主锚点，计算
/// `hex(sha256("{role}\x1f{message_id}\x1f{sha256(content)}"))` 并截取前 16 个字符。
/// 消息内容与序号、角色任一变化都会改变指纹。
///
/// `cut == history.len()` 是合法状态（摘要覆盖整个历史），此时只校验前一条消息。
///
/// 以下情况返回 `None`：
/// - `cut == 0`（没有前一条消息）；
/// - `cut > history.len()`（越界）；
/// - `history[cut - 1]` 的 `message_id == 0`，或存在且 `history[cut]` 的
///   `message_id == 0`（运行时编号缺失，无法稳定锚定）。
pub fn boundary_fingerprint(history: &[Message], cut: usize) -> Option<String> {
    if cut == 0 || cut > history.len() {
        return None;
    }
    fingerprint_message_pair(&history[cut - 1], history.get(cut))
}

fn fingerprint_message_pair(prev: &Message, next: Option<&Message>) -> Option<String> {
    let prev_id = usable_message_id(prev)?;
    // 后一条消息本身不参与哈希，但缺失运行时编号时同样无法锚定边界。
    if let Some(next) = next {
        usable_message_id(next)?;
    }

    let payload = format!(
        "{}\x1f{}\x1f{}",
        role_name(&prev.role),
        prev_id,
        sha256_hex(prev.content.as_bytes())
    );
    let digest = sha256_hex(payload.as_bytes());
    Some(digest[..16].to_string())
}

fn usable_message_id(msg: &Message) -> Option<u64> {
    (msg.message_id != 0).then_some(msg.message_id)
}

fn role_name(role: &Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 构造折叠历史用的摘要伪消息。
///
/// 角色固定为 `User`，内容以 [`SUMMARY_PREFIX`] 开头后接换行与摘要正文；
/// 不带 `message_id`（= 0），保证其不会被持久化或参与序号分配。
pub fn summary_pseudo_message(summary: &str) -> Message {
    let content = format!("{SUMMARY_PREFIX}\n{summary}");
    let mut msg = Message::user(content);
    msg.estimated_tokens = estimate_message_tokens(&msg);
    msg
}

/// 构造回合内折叠用的摘要伪消息。
///
/// 与 [`summary_pseudo_message`] 同规约：角色固定为 `User`，内容以
/// [`TURN_SUMMARY_PREFIX`] 开头后接换行与摘要正文；不带 `message_id`（= 0）。
pub fn turn_summary_pseudo_message(summary: &str) -> Message {
    let content = format!("{TURN_SUMMARY_PREFIX}\n{summary}");
    let mut msg = Message::user(content);
    msg.estimated_tokens = estimate_message_tokens(&msg);
    msg
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod turn_cut_tests;
#[cfg(test)]
mod turn_summary_input_tests;
