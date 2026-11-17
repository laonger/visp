use super::*;
use serde_json::json;
use visp_core::agent_definition::{PermissionDecision, check_permission};

fn registry() -> AgentRegistry {
    let mut registry = AgentRegistry::new();
    register_builtin_agents(&mut registry);
    registry
}

fn rules_of(name: &str) -> Vec<PermissionRule> {
    registry()
        .get(name)
        .unwrap_or_else(|| panic!("agent '{name}' not registered"))
        .permission
        .clone()
}

// ── default ─────────────────────────────────────────────────────────

#[test]
fn test_default_has_wildcard_allow() {
    let rules = rules_of("default");
    assert!(
        rules
            .iter()
            .any(|r| r.permission == "*" && r.action == PermissionAction::Allow),
        "default 应含 *: Allow 规则，实际: {rules:?}"
    );
}

#[test]
fn test_default_allows_any_tool_behavior() {
    let rules = rules_of("default");
    assert_eq!(
        check_permission("bash", &json!({}), &rules, false),
        PermissionDecision::Allowed
    );
    assert_eq!(
        check_permission("edit", &json!({}), &rules, false),
        PermissionDecision::Allowed
    );
    assert_eq!(
        check_permission("task", &json!({}), &rules, true),
        PermissionDecision::Allowed
    );
}

// ── fixer ───────────────────────────────────────────────────────────

#[test]
fn test_fixer_rules_are_wildcard_allow_then_agent_deny() {
    let rules = rules_of("fixer");
    assert_eq!(rules.len(), 2, "fixer 应恰为两条规则，实际: {rules:?}");
    assert_eq!(rules[0].permission, "*");
    assert_eq!(rules[0].pattern, "*");
    assert_eq!(rules[0].action, PermissionAction::Allow);
    assert_eq!(rules[1].permission, "agent");
    assert_eq!(rules[1].pattern, "*");
    assert_eq!(rules[1].action, PermissionAction::Deny);
    assert!(
        rules.iter().all(|r| r.permission != "task"),
        "fixer 不应再含过时的 task 规则: {rules:?}"
    );
}

#[test]
fn test_fixer_allows_tools_but_denies_agent_delegation() {
    let rules = rules_of("fixer");
    assert_eq!(
        check_permission("bash", &json!({}), &rules, false),
        PermissionDecision::Allowed
    );
    assert_eq!(
        check_permission("edit_file", &json!({}), &rules, false),
        PermissionDecision::Allowed
    );
    assert!(matches!(
        check_permission("task", &json!({}), &rules, true),
        PermissionDecision::Denied(_)
    ));
}

// ── painter ─────────────────────────────────────────────────────────

#[test]
fn test_painter_has_no_permission_rules() {
    assert!(
        rules_of("painter").is_empty(),
        "painter 应无任何权限规则（不调用工具）"
    );
}

// ── explorer / vision ───────────────────────────────────────────────

#[test]
fn test_explorer_rules_unchanged_explicit_enumeration() {
    let rules = rules_of("explorer");
    let names: Vec<&str> = rules.iter().map(|r| r.permission.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "read_file",
            "grep",
            "glob",
            "fetch_web",
            "codegraph_search",
            "codegraph_get_details",
            "codegraph_context",
            "codegraph_trace",
            "codegraph_impact",
        ]
    );
    assert!(rules.iter().all(|r| r.action == PermissionAction::Allow));

    // 显式枚举：未列出的工具（含 MCP 动态工具）应被拒绝
    assert!(matches!(
        check_permission("bash", &json!({}), &rules, false),
        PermissionDecision::Denied(_)
    ));
}

#[test]
fn test_vision_rules_unchanged_explicit_enumeration() {
    let rules = rules_of("vision");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].permission, "read_file");
    assert_eq!(rules[0].pattern, "*");
    assert_eq!(rules[0].action, PermissionAction::Allow);
}
