pub mod config;
pub mod hooks;
pub mod path;
pub mod prompt;
pub mod rules;
pub mod skills;
pub mod summary_template;
pub mod trust;

pub use config::{
    AgentSection, BuiltinAgentConfig, CompactionSection, DaemonConfig, DaemonSection,
    InTurnSection, LangfuseCaptureConfig, LangfuseConfig, LlmConfig, LlmModelConfig, LlmSection,
    McpConfig, McpServerConfig, McpTransport, ModelInfo, NotificationProtocol, NotificationSection,
    ObservabilityConfig, OtlpConfig, PruningSection, StorageSection, ToolsSection, Wire,
    apply_config_update, apply_model_override, build_llm_config_from_model, default_wire,
    init_config, load_config, merge_session_config, model_config_to_info,
    normalize_compaction_section, proto_to_llm_config, resolve_model, resolve_model_key,
    save_config, supported_wires, validate_compaction_section,
};
pub use hooks::{
    DEFAULT_HOOK_TIMEOUT_MS, HookConfigError, HookRule, HookScope, HooksConfig, OnFull,
    deserialize_hooks_lenient, merge_hooks,
};
pub use path::{
    agents_md_ancestors, agents_md_ancestors_with_home, home_dir, hook_trust_file,
    hooks_dir_project,
};
pub use prompt::DEFAULT_SYSTEM_PROMPT;
pub use rules::{RuleEngine, RuleFile, RuleSet};
pub use skills::{
    BuiltinSkill, builtin_skills, find_builtin_skill, load_skills, strip_frontmatter,
};
pub use summary_template::{
    DEFAULT_SUMMARY_TEMPLATE, DEFAULT_SUMMARY_TEMPLATE_VERSION, REQUIRED_PLACEHOLDERS,
    SummaryTemplate, SummaryTemplateCache, load_summary_template, resolve_summary_template_path,
};
pub use trust::{HookTrustRecord, HookTrustStore, TrustError, TrustReason, TrustStatus, verify};

#[cfg(test)]
mod summary_template_tests;
