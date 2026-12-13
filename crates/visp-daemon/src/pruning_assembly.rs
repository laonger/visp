//! 上下文剪裁装配（daemon 侧）：配置 → [`ContextTrimmer`] 工厂 + 按会话索引事件入口。
//!
//! 依据 `[pruning]` 配置选择注入 `AgentLoopContext` 的裁剪器：
//! - `enabled = true`：注入会话维度工厂，core `start_loop` 经
//!   [`ContextTrimmer::session_trimmer`] 取该会话专属 `PruningTrimmer`；
//! - `enabled = false`：`DefaultContextTrimmer`（仅工具输出截断，零索引开销）。
//!
//! **索引按 session 隔离**（P0-2）：`message_id` / `EntryId` 是会话内自增的裸 u64，
//! 共享单例会跨会话碰撞（`entries_for_message` / `mark_pruned` 误命中）。因此每个
//! 会话惰性创建一份 `PruningTrimmer` + `ContextIndex`，装配层只做 `session_id → 实例`
//! 的映射；`remove_session` 在会话结束时丢弃对应状态。
//!
//! 事件侧入口集中在本模块：[`ContextTrimmerAssembly::record_tool_result`] 及其
//! `record_*` 变体把工具完成 / 文件写入 / bash 完成投递给**该会话**的索引。
//! `message_id` 由 core 的消息分配点提供，`AgentEvent` 本身不携带，故由调用方透传；
//! `ToolCompleted` 与 `FileWritten`/`WorkspaceChanged` 的展开也在此完成（`bash`
//! 无论成败都发 `WorkspaceChanged`）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use visp_config::PruningSection;
use visp_context::DefaultContextTrimmer;
use visp_context::TOOL_OUTPUT_MAX_CHARS;
use visp_context::engine::PruningEngine;
use visp_context::index::{ContextEvent, ContextIndex};
use visp_context::trimmer::PruningTrimmer;
use visp_core::context::{ContextTrimmer, TrimContext, TrimWriteback};
use visp_core::message::Message;

/// 装配的共享状态：引擎参数 + 每会话惰性创建的子剪裁器。
struct AssemblyInner {
    /// `None` 表示剪裁关闭（仅默认截断）。
    engine: Option<PruningEngine>,
    /// 工厂自身被直接 trim 时（无会话上下文）使用的兜底裁剪器。
    fallback: DefaultContextTrimmer,
    sessions: Mutex<HashMap<String, Arc<PruningTrimmer>>>,
}

/// 剪裁装配结果：既提供注入用的裁剪器工厂，也提供按会话的索引事件入口。
#[derive(Clone)]
pub struct ContextTrimmerAssembly {
    inner: Arc<AssemblyInner>,
}

impl ContextTrimmerAssembly {
    /// 按 `[pruning]` 配置装配裁剪器。
    pub fn from_section(section: &PruningSection) -> Self {
        let engine = section.enabled.then_some(PruningEngine {
            safety_margin_tokens: section.safety_margin_tokens,
            min_reclaim_tokens: section.min_reclaim_tokens,
        });
        Self {
            inner: Arc::new(AssemblyInner {
                engine,
                fallback: DefaultContextTrimmer {
                    head_turns: 5,
                    tail_turns: 10,
                    tool_output_max_chars: TOOL_OUTPUT_MAX_CHARS,
                },
                sessions: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// 注入 `AgentLoopContext.context_trimmer` 的裁剪器工厂。
    pub fn trimmer(&self) -> Arc<dyn ContextTrimmer + Send + Sync> {
        Arc::new(self.clone())
    }

    /// 是否装配了索引驱动的剪裁器。
    pub fn is_pruning(&self) -> bool {
        self.inner.engine.is_some()
    }

    /// 某会话的剪裁器（惰性创建；剪裁关闭时为 `None`）。
    pub fn pruner_for(&self, session_id: &str) -> Option<Arc<PruningTrimmer>> {
        let engine = self.inner.engine?;
        let mut sessions = self.inner.sessions.lock().unwrap();
        Some(Arc::clone(
            sessions.entry(session_id.to_string()).or_insert_with(|| {
                Arc::new(PruningTrimmer::from_shared(
                    Arc::new(ContextIndex::new()),
                    engine,
                ))
            }),
        ))
    }

    /// 某会话的索引句柄；剪裁关闭时为 `None`。
    pub fn index_for_session(&self, session_id: &str) -> Option<Arc<ContextIndex>> {
        self.pruner_for(session_id)
            .map(|trimmer| trimmer.index_arc())
    }

    /// 丢弃会话的剪裁状态（会话结束/删除时调用）。
    pub fn remove_session(&self, session_id: &str) {
        self.inner.sessions.lock().unwrap().remove(session_id);
    }

    /// 记录一次工具调用结果（core 工具结果处理点调用）。
    ///
    /// 展开规则：
    /// - 所有工具（含失败）→ `ToolCompleted` 建条目；
    /// - `write_file` / `edit_file` **成功** → 追加 `FileWritten { path }`（失败写不应
    ///   使既有读取条目失效；参数解析失败则跳过）；
    /// - `bash` → 追加 `WorkspaceChanged`（无论成败，失败命令也可能改动工作区）。
    #[allow(clippy::too_many_arguments)]
    pub fn record_tool_result(
        &self,
        session_id: &str,
        message_id: u64,
        tool_name: &str,
        arguments_json: &str,
        output: &str,
        is_error: bool,
    ) {
        let Some(index) = self.index_for_session(session_id) else {
            return;
        };
        index.handle(ContextEvent::ToolCompleted {
            message_id,
            tool_name: tool_name.to_string(),
            arguments_json: arguments_json.to_string(),
            output: output.to_string(),
        });
        match tool_name {
            "write_file" | "edit_file" if !is_error => {
                if let Some(path) = extract_path(arguments_json) {
                    index.handle(ContextEvent::FileWritten { path });
                }
            }
            "bash" => index.handle(ContextEvent::WorkspaceChanged),
            _ => {}
        }
    }

    /// 记录一次成功的文件写入（该会话内路径失效 + revision 递增）。
    pub fn record_file_written(&self, session_id: &str, path: &str) {
        if let Some(index) = self.index_for_session(session_id) {
            index.handle(ContextEvent::FileWritten {
                path: path.to_string(),
            });
        }
    }

    /// 记录一次 `bash` 执行完成（无论成败，仅影响该会话）。
    pub fn record_workspace_changed(&self, session_id: &str) {
        if let Some(index) = self.index_for_session(session_id) {
            index.handle(ContextEvent::WorkspaceChanged);
        }
    }
}

impl ContextTrimmer for ContextTrimmerAssembly {
    /// 工厂自身不持有会话上下文：仅做兜底截断（正常路径应经 `session_trimmer` 取实例）。
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message> {
        self.inner.fallback.trim(input)
    }

    fn take_writebacks(&self) -> Vec<TrimWriteback> {
        // 回写由 per-session `PruningTrimmer` 持有；工厂层面没有可回写内容。
        Vec::new()
    }

    fn session_trimmer(&self, session_id: &str) -> Option<Arc<dyn ContextTrimmer + Send + Sync>> {
        self.pruner_for(session_id)
            .map(|trimmer| trimmer as Arc<dyn ContextTrimmer + Send + Sync>)
    }

    /// 会话结束：丢弃该会话的索引与裁剪器（P0-2 生命周期跟随会话）。
    fn remove_session(&self, session_id: &str) {
        self.inner.sessions.lock().unwrap().remove(session_id);
    }
}

/// 从工具参数 JSON 中提取 `path` 字段（解析失败返回 `None`，安全降级）。
fn extract_path(arguments_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(arguments_json)
        .ok()?
        .get("path")?
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
#[path = "pruning_assembly_tests.rs"]
mod tests;
