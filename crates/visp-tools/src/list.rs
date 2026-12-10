//! 列出指定路径下的文件和目录
//!
//! 单层列出（非递归），目录在前、文件在后，各自按名称排序。
//! 目录名以 `/` 结尾标记，文件附带字节大小。

use async_trait::async_trait;
use serde_json::Value;
use std::path::PathBuf;

use crate::path::validate_path;
use crate::truncate::DEFAULT_MAX_OUTPUT_BYTES;
use crate::truncate::truncate_output;
use visp_core::tool::{Tool, ToolContext, ToolResult};

/// 列出目录内容工具
pub struct List;

impl Default for List {
    fn default() -> Self {
        Self
    }
}

impl List {
    /// 从 daemon 配置的 raw toml 值构造（当前无可配置项，保留接口一致性）
    pub fn from_toml(_raw: Option<&toml::Value>) -> Self {
        Self
    }
}

#[async_trait]
impl Tool for List {
    fn name(&self) -> &str {
        "list_files"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "List all files and directories under a given path (single level, non-recursive). \
         Directories are listed first with a trailing '/', then files with their byte size. \
         Use this to explore a directory's structure before reading specific files. \
         For recursive search by name pattern, use glob instead."
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Directory to list, relative to project root. Defaults to working directory."
                }
            }
        })
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> ToolResult {
        let target = match arguments
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(p) => {
                let user_path = PathBuf::from(p);
                match validate_path(&user_path, &context.working_dir) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::error(e),
                }
            }
            None => context.working_dir.clone(),
        };

        let target = std::fs::canonicalize(&target).unwrap_or(target);
        let working_dir = std::fs::canonicalize(&context.working_dir)
            .unwrap_or_else(|_| context.working_dir.clone());
        let result = tokio::task::spawn_blocking(move || read_entries(&target, &working_dir)).await;
        match result {
            Ok(Ok(output)) => {
                if output.is_empty() {
                    ToolResult::success("(empty directory)".to_string())
                } else {
                    ToolResult::success(truncate_output(&output, DEFAULT_MAX_OUTPUT_BYTES))
                }
            }
            Ok(Err(e)) => ToolResult::error(e),
            Err(e) => ToolResult::error(format!("List task failed: {e}")),
        }
    }
}

/// 读取目录并格式化输出；返回 Err 为用户可读错误信息
fn read_entries(target: &std::path::Path, working_dir: &std::path::Path) -> Result<String, String> {
    let mut dirs: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();

    let entries = std::fs::read_dir(target)
        .map_err(|e| format!("Cannot list directory {}: {e}", target.display()))?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read entry: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let metadata = entry
            .metadata()
            .map_err(|e| format!("Failed to read metadata for {name}: {e}"))?;
        if metadata.is_dir() {
            dirs.push(format!("{name}/"));
        } else if metadata.is_file() {
            files.push(format!("{} ({})", name, format_size(metadata.len())));
        }
        // 符号链接等其他类型：按 is_dir/is_file 之外的类型跳过，避免误报
    }

    dirs.sort();
    files.sort();

    if dirs.is_empty() && files.is_empty() {
        return Ok(String::new());
    }

    // 相对路径头（从 project root 算起），节省 token
    let relative = target.strip_prefix(working_dir).unwrap_or(target);
    let header = match relative.to_str() {
        Some(s) if !s.is_empty() => format!("Contents of {s}:\n"),
        _ => "Contents of .:\n".to_string(),
    };

    let mut lines = Vec::with_capacity(dirs.len() + files.len());
    lines.extend(dirs);
    lines.extend(files);
    Ok(format!("{header}{}", lines.join("\n")))
}

/// 字节大小的简短可读格式
fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.1}MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1}KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;
