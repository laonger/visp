use super::*;
use crate::agent::{AgentKind, render_tool_guide};
use crate::context::NoopTrimmer;
use crate::prompt::PromptBuilder;
use crate::tool::{Tool, ToolContext, ToolResult};
use crate::tool_registry::ToolRegistry;
use std::path::Path;
use std::sync::Arc;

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

fn registry_with_tools() -> ToolRegistry {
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
    registry
        .register(Arc::new(MockTool {
            name: "codegraph_context",
            category: "analyze",
        }))
        .unwrap();
    registry
}

#[test]
fn snapshot_matches_manual_composition() {
    let registry = registry_with_tools();
    let template = "You are a test agent.";
    let rules = "## Rules\n- be nice";
    let working_dir = Path::new("/tmp/project");

    let snapshot = build_system_snapshot(
        template,
        rules,
        &registry,
        working_dir,
        AgentKind::Primary,
        8000,
        1000,
        None,
    );

    let guide = render_tool_guide(&registry);
    let enriched = format!("{template}{guide}");
    let manual = PromptBuilder::build(
        &enriched,
        rules,
        &[],
        working_dir,
        SNAPSHOT_DATE,
        AgentKind::Primary,
        Some(8000),
        1000,
        &NoopTrimmer,
    );

    assert_eq!(snapshot.system_content, manual[0].content);
}

#[test]
fn snapshot_fixed_date() {
    let registry = ToolRegistry::new();
    let snapshot = build_system_snapshot(
        "template",
        "",
        &registry,
        Path::new("/tmp"),
        AgentKind::Sub,
        8000,
        1000,
        None,
    );
    assert!(snapshot.system_content.contains("Date: 2000-01-01"));
}

#[test]
fn snapshot_tools_json() {
    let registry = registry_with_tools();
    let snapshot = build_system_snapshot(
        "template",
        "",
        &registry,
        Path::new("/tmp"),
        AgentKind::Primary,
        8000,
        1000,
        None,
    );

    let parsed: serde_json::Value = serde_json::from_str(&snapshot.tools_json).unwrap();
    let expected = serde_json::to_value(registry.definitions()).unwrap();
    assert_eq!(parsed, expected);

    // 两次调用顺序稳定
    let again = build_system_snapshot(
        "template",
        "",
        &registry,
        Path::new("/tmp"),
        AgentKind::Primary,
        8000,
        1000,
        None,
    );
    assert_eq!(snapshot.tools_json, again.tools_json);
}

#[test]
fn snapshot_no_tools() {
    let registry = ToolRegistry::new();
    let snapshot = build_system_snapshot(
        "template",
        "",
        &registry,
        Path::new("/tmp"),
        AgentKind::Primary,
        8000,
        1000,
        None,
    );
    assert_eq!(snapshot.tools_json, "");
}

#[test]
fn snapshot_contains_rules() {
    let registry = ToolRegistry::new();
    let snapshot = build_system_snapshot(
        "template",
        "## My Rules\n- always test",
        &registry,
        Path::new("/tmp"),
        AgentKind::Primary,
        8000,
        1000,
        None,
    );
    assert!(
        snapshot
            .system_content
            .contains("## My Rules\n- always test")
    );
}
