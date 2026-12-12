//! 上下文压缩（compaction）的基础契约。
//!
//! 本模块只提供纯类型与纯函数：checkpoint 记录、边界指纹、摘要伪消息、
//! 折叠视图与 checkpoint 存储抽象，不涉及数据库、LLM 或任何 IO。

mod fold;

pub use fold::{FoldView, fold_history};

use sha2::{Digest, Sha256};

use crate::error::SessionError;
use crate::message::{Message, Role, estimate_message_tokens, estimate_tokens};

/// 摘要伪消息的固定前缀。
pub const SUMMARY_PREFIX: &str = "以下是此前对话的结构化摘要";

/// 上下文压缩的运行期策略（daemon 解析 `[compaction]` 配置后的结果）。
///
/// 纯数据载体：不含 IO，也不做任何阈值校验；非法组合（如
/// `target_ratio >= trigger_ratio`）由配置层负责拦截。
#[derive(Debug, Clone, PartialEq)]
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
    /// 摘要 LLM 调用超时（秒）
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
        }
    }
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
