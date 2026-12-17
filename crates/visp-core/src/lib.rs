pub mod agent;
pub mod agent_definition;
pub mod agent_loop;
pub mod agent_registry;
pub mod approval;
pub mod bus;
pub mod compaction;
pub mod context;
pub mod error;
pub mod message;
pub mod prompt;
pub mod prompt_snapshot;
pub mod provider;
pub mod provider_metadata;
pub mod rules;
pub mod sanitize;
pub mod session;
pub mod skill;
pub mod subagent_result;
pub mod tool;
pub mod tool_registry;
pub mod trace_context;

#[cfg(test)]
mod compaction_tests;

// Re-export 常用类型
pub use approval::{ApprovalDecision, ApprovalDecisionStore, ApprovalRecord};
pub use bus::{BusEvent, EventPublisher};
pub use compaction::{
    CheckpointStore, CompactionCheckpoint, CompactionPolicy, FoldView, SUMMARY_PREFIX,
    TURN_SUMMARY_PREFIX, boundary_fingerprint, fold_history, fold_history_with_turn,
    summary_pseudo_message, turn_summary_pseudo_message,
};
pub use error::{CoreError, LlmError, SessionError};
pub use message::{Message, MessageType, Role, ToolCallRequest, ToolDefinition, UserQueryInfo};
pub use provider::{CacheSemantics, ChatEvent, LlmConfig, LlmProvider};
pub use provider_metadata::ProviderMetadata;
pub use tool::{Tool, ToolContext, ToolResult};
pub use trace_context::{TraceContext, TraceContextError};
