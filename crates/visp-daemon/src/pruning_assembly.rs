//! 上下文剪裁装配（daemon 侧）：配置 → [`ContextTrimmer`] + 索引事件入口。
//!
//! 依据 `[pruning]` 配置选择注入 `AgentLoopContext` 的裁剪器：
//! - `enabled = true`：`PruningTrimmer`（索引驱动的占位符剪裁）；
//! - `enabled = false`：`DefaultContextTrimmer`（仅工具输出截断，零索引开销）。
//!
//! 事件侧入口集中在本模块：[`ContextTrimmerAssembly::record_tool_result`] 及其
//! `record_*` 变体把工具完成 / 文件写入 / bash 完成投递给索引（设计 §5.2）。
//! `message_id` 由 core 的消息分配点提供，`AgentEvent` 本身不携带，故由调用方透传；
//! `ToolCompleted` 与 `FileWritten`/`WorkspaceChanged` 的展开也在此完成（`bash`
//! 无论成败都发 `WorkspaceChanged`）。
//!
//! 注意：当前 daemon 全局装配单个裁剪器实例（与既有架构一致），索引随该实例存活；
//! per-loop 索引隔离依赖 core `start_loop` 后续改造。

use std::sync::Arc;

use visp_config::PruningSection;
use visp_context::DefaultContextTrimmer;
use visp_context::engine::PruningEngine;
use visp_context::index::{ContextEvent, ContextIndex};
use visp_context::trimmer::PruningTrimmer;
use visp_core::context::ContextTrimmer;

/// 兜底 trimmer 的工具输出截断上限（与 `DefaultContextTrimmer` 默认值一致）。
const TOOL_OUTPUT_MAX_CHARS: usize = 8_000;

/// 裁剪器槽位：决定装配出的具体实现。
enum TrimmerSlot {
    /// 剪裁关闭：仅工具输出截断。
    Default(Arc<DefaultContextTrimmer>),
    /// 剪裁开启：索引驱动的占位符替换（索引归该实例所有）。
    Pruning(Arc<PruningTrimmer>),
}

/// 剪裁装配结果：既提供注入用的裁剪器，也提供索引事件入口。
pub struct ContextTrimmerAssembly {
    slot: TrimmerSlot,
}

impl ContextTrimmerAssembly {
    /// 按 `[pruning]` 配置装配裁剪器。
    pub fn from_section(section: &PruningSection) -> Self {
        if section.enabled {
            let index = ContextIndex::new();
            let engine = PruningEngine {
                safety_margin_tokens: section.safety_margin_tokens,
                min_reclaim_tokens: section.min_reclaim_tokens,
            };
            Self {
                slot: TrimmerSlot::Pruning(Arc::new(PruningTrimmer::new(index, engine))),
            }
        } else {
            Self {
                slot: TrimmerSlot::Default(Arc::new(DefaultContextTrimmer {
                    head_turns: 5,
                    tail_turns: 10,
                    tool_output_max_chars: TOOL_OUTPUT_MAX_CHARS,
                })),
            }
        }
    }

    /// 注入 `AgentLoopContext.context_trimmer` 的裁剪器。
    pub fn trimmer(&self) -> Arc<dyn ContextTrimmer + Send + Sync> {
        match &self.slot {
            TrimmerSlot::Default(trimmer) => {
                let concrete = Arc::clone(trimmer);
                let erased: Arc<dyn ContextTrimmer + Send + Sync> = concrete;
                erased
            }
            TrimmerSlot::Pruning(trimmer) => {
                let concrete = Arc::clone(trimmer);
                let erased: Arc<dyn ContextTrimmer + Send + Sync> = concrete;
                erased
            }
        }
    }

    /// 是否装配了索引驱动的剪裁器。
    pub fn is_pruning(&self) -> bool {
        matches!(self.slot, TrimmerSlot::Pruning(_))
    }

    /// 事件侧索引句柄；剪裁关闭时为 `None`（事件入口全部退化为空操作）。
    pub fn index(&self) -> Option<&ContextIndex> {
        match &self.slot {
            TrimmerSlot::Pruning(trimmer) => Some(trimmer.index()),
            TrimmerSlot::Default(_) => None,
        }
    }

    /// 记录一次工具调用结果（core 工具结果处理点调用）。
    ///
    /// 展开规则：
    /// - 所有工具（含失败）→ `ToolCompleted` 建条目；
    /// - `write_file` / `edit_file` **成功** → 追加 `FileWritten { path }`（失败写不应
    ///   使既有读取条目失效；参数解析失败则跳过）；
    /// - `bash` → 追加 `WorkspaceChanged`（无论成败，失败命令也可能改动工作区）。
    pub fn record_tool_result(
        &self,
        message_id: u64,
        tool_name: &str,
        arguments_json: &str,
        output: &str,
        is_error: bool,
    ) {
        let Some(index) = self.index() else {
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

    /// 记录一次成功的文件写入（路径失效 + revision 递增）。
    pub fn record_file_written(&self, path: &str) {
        if let Some(index) = self.index() {
            index.handle(ContextEvent::FileWritten {
                path: path.to_string(),
            });
        }
    }

    /// 记录一次 `bash` 执行完成（无论成败）。
    pub fn record_workspace_changed(&self) {
        if let Some(index) = self.index() {
            index.handle(ContextEvent::WorkspaceChanged);
        }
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
