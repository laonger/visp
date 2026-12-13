//! 工具审批决策的持久化契约。
//!
//! 审批决策独立于对话历史：写入专用审计表，不进入 prompt，也不计入 token。
//! 本模块只提供纯类型与存储抽象，不涉及数据库或任何 IO。

use crate::error::SessionError;

/// 工具审批的最终决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApprovalDecision {
    /// 本次允许
    Approve,
    /// 本次拒绝
    Deny,
    /// 始终允许（写入会话的已审批工具集合）
    AlwaysAllow,
    /// 审批未获响应（用户中断或超时），不代表用户的显式决定
    Interrupted,
}

impl ApprovalDecision {
    /// 持久化字符串（与 `approval_decision.decision` 列取值一致）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deny => "deny",
            Self::AlwaysAllow => "always_allow",
            Self::Interrupted => "interrupted",
        }
    }

    /// 从持久化字符串解析；未知取值返回 `None`。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "approve" => Some(Self::Approve),
            "deny" => Some(Self::Deny),
            "always_allow" => Some(Self::AlwaysAllow),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }
}

/// 一条审批审计记录。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApprovalRecord {
    /// 所属会话 ID
    pub session_id: String,
    /// 触发审批的工具调用 ID（无则 None）
    pub tool_call_id: Option<String>,
    /// 工具名
    pub tool_name: String,
    /// 最终决策
    pub decision: ApprovalDecision,
    /// 补充说明（如 `timeout` / `cancelled` / 用户自定义输入）
    pub detail: Option<String>,
    /// 创建时间（Unix 毫秒）
    pub created_at: i64,
}

/// 审批决策存储抽象。
///
/// 与 [`crate::compaction::CheckpointStore`] 一致，失败统一使用
/// [`SessionError`]；内存 / 测试 store 不必实现。
pub trait ApprovalDecisionStore: Send + Sync {
    /// 插入一条审批记录。
    fn insert_approval(&self, rec: &ApprovalRecord) -> Result<(), SessionError>;

    /// 按写入顺序（`id` 升序）列出该会话的全部审批记录。
    fn list_approvals(&self, session_id: &str) -> Result<Vec<ApprovalRecord>, SessionError>;
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;
