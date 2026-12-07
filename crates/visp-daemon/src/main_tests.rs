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
