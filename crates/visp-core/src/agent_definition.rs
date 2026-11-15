/// Agent 模式
#[derive(Debug, Clone, PartialEq)]
pub enum AgentMode {
    /// 主 Agent，用户可直接选择
    Primary,
    /// 子 Agent，仅通过 task 工具调用
    Subagent,
    /// 两者皆可
    All,
}

/// 权限动作
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PermissionAction {
    Allow,
    Deny,
}

/// 权限规则三元组
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PermissionRule {
    /// 工具名，如 "edit"，"*" 表示所有工具
    pub permission: String,
    /// 参数路径 glob，如 "*" 表示所有路径
    pub pattern: String,
    /// 允许或拒绝
    pub action: PermissionAction,
}

/// Agent 静态定义
#[derive(Debug, Clone, PartialEq)]
pub struct AgentDefinition {
    pub name: String,
    pub description: String,
    pub mode: AgentMode,
    /// 使用的模型 key（可选，未指定则继承 session 默认模型）
    pub model: Option<String>,
    pub temperature: Option<f32>,
    /// 最大 agentic 迭代次数
    pub steps: Option<u32>,
    /// 权限规则集
    pub permission: Vec<PermissionRule>,
    /// 允许调用的子 Agent 名称列表（空列表表示不限制，仅指业务逻辑层面）
    pub allowed_sub_agents: Vec<String>,
    /// 系统提示词
    pub system_prompt: String,
}

/// 权限检查结果
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionDecision {
    Allowed,
    Denied(String),
}

/// 是否为通配兜底 deny 规则 `*: Deny / *`
fn is_deny_all(rule: &PermissionRule) -> bool {
    rule.permission == "*" && rule.pattern == "*" && rule.action == PermissionAction::Deny
}

/// 合并三组权限规则：父 session deny → 父 agent deny → 子 agent 规则 → 兜底 `*: deny`
/// 父级通配兜底 deny 不复制（由末尾兜底保证），避免子 agent 全部被拒。
pub fn merge_permissions(
    parent_session_permission: &[PermissionRule],
    parent_agent_permission: &[PermissionRule],
    subagent_permission: &[PermissionRule],
) -> Vec<PermissionRule> {
    let mut result = Vec::new();

    // 1. 父 session 的 deny 规则
    //    跳过父级通配兜底 `*: Deny / *`：父级全拒由子规则末尾兜底天然保证，
    //    若复制到前部会让子 agent 通配轮先命中 deny 而全部工具被拒。
    for rule in parent_session_permission {
        if rule.action == PermissionAction::Deny && !is_deny_all(rule) {
            result.push(rule.clone());
        }
    }

    // 2. 父 agent 的 deny 规则（同样跳过通配兜底）
    for rule in parent_agent_permission {
        if rule.action == PermissionAction::Deny && !is_deny_all(rule) {
            result.push(rule.clone());
        }
    }

    // 3. 子 agent 的所有规则
    result.extend(subagent_permission.iter().cloned());

    // 4. 兜底 *: deny（如果没有显式 *: deny）
    if !result.iter().any(is_deny_all) {
        result.push(PermissionRule {
            permission: "*".to_string(),
            pattern: "*".to_string(),
            action: PermissionAction::Deny,
        });
    }

    result
}

/// 检查工具调用是否被允许（严格白名单：未匹配 = 拒绝）
///
/// 三轮匹配，轮次优先于列表顺序：
/// 1. 精确匹配 `permission == name`
/// 2. 伪键匹配 `permission == "agent"`（仅当 `is_agent_tool` 为 true）
/// 3. 通配匹配 `permission == "*"`
///
/// 每轮按列表顺序取第一条命中；全部轮次无命中时拒绝。
pub fn check_permission(
    name: &str,
    args: &serde_json::Value,
    rules: &[PermissionRule],
    is_agent_tool: bool,
) -> PermissionDecision {
    let args_str = args.to_string();

    let matches_args = |rule: &PermissionRule| -> bool {
        rule.pattern == "*" || args_str.contains(&rule.pattern)
    };

    let decide = |rule: &PermissionRule, wildcard: bool| -> PermissionDecision {
        match rule.action {
            PermissionAction::Allow => PermissionDecision::Allowed,
            PermissionAction::Deny => {
                if wildcard {
                    PermissionDecision::Denied(format!(
                        "permission denied: tool '{}' blocked by wildcard rule",
                        name
                    ))
                } else {
                    PermissionDecision::Denied(format!(
                        "permission denied: tool '{}' is blocked by rule '{}'",
                        name, rule.permission
                    ))
                }
            }
        }
    };

    // 第一轮：精确匹配 permission
    for rule in rules {
        if rule.permission == name && matches_args(rule) {
            return decide(rule, false);
        }
    }

    // 第二轮：伪键 permission="agent"（仅 agent 工具）
    if is_agent_tool {
        for rule in rules {
            if rule.permission == "agent" && matches_args(rule) {
                return decide(rule, false);
            }
        }
    }

    // 第三轮：通配匹配 permission="*"
    for rule in rules {
        if rule.permission == "*" && matches_args(rule) {
            return decide(rule, true);
        }
    }

    // 无匹配 → 拒绝（严格白名单）
    PermissionDecision::Denied(format!(
        "permission denied: no rule allows tool '{}'",
        name
    ))
}

#[cfg(test)]
#[path = "agent_definition_tests.rs"]
mod tests;
