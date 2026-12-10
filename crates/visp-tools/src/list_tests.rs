//! List 工具测试

use super::*;
use std::fs;
use tempfile::TempDir;
use visp_core::tool::ToolContext;

fn ctx_with(dir: &TempDir) -> ToolContext {
    ToolContext {
        working_dir: dir.path().to_path_buf(),
        session_id: None,
        permission_rules: None,
        global_tx: None,
        visp_trace_id: None,
        iter_span_w3c_id: None,
    }
}

#[tokio::test]
async fn lists_dirs_first_then_files_with_sizes() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("zdir")).unwrap();
    fs::create_dir(tmp.path().join("adir")).unwrap();
    fs::write(tmp.path().join("b.txt"), "hello").unwrap(); // 5B
    fs::write(tmp.path().join("a.txt"), vec![0u8; 2048]).unwrap(); // 2KB

    let result = List.execute(serde_json::json!({}), &ctx_with(&tmp)).await;
    assert!(!result.is_error);
    let lines: Vec<&str> = result.content.lines().collect();
    // 头 + 目录在前（字母序）+ 文件在后（字母序）
    assert_eq!(lines[0], "Contents of .:");
    assert_eq!(lines[1], "adir/");
    assert_eq!(lines[2], "zdir/");
    assert_eq!(lines[3], "a.txt (2.0KB)");
    assert_eq!(lines[4], "b.txt (5B)");
}

#[tokio::test]
async fn lists_subdirectory_via_path_param() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("sub")).unwrap();
    fs::write(tmp.path().join("sub").join("x.rs"), "fn main() {}").unwrap();

    let result = List
        .execute(serde_json::json!({"path": "sub"}), &ctx_with(&tmp))
        .await;
    assert!(!result.is_error);
    assert_eq!(result.content, "Contents of sub:\nx.rs (12B)");
}

#[tokio::test]
async fn empty_directory_reports_empty() {
    let tmp = TempDir::new().unwrap();
    let result = List.execute(serde_json::json!({}), &ctx_with(&tmp)).await;
    assert!(!result.is_error);
    assert_eq!(result.content, "(empty directory)");
}

#[tokio::test]
async fn missing_path_is_error() {
    let tmp = TempDir::new().unwrap();
    let result = List
        .execute(serde_json::json!({"path": "no_such_dir"}), &ctx_with(&tmp))
        .await;
    assert!(result.is_error);
    assert!(result.content.contains("Path resolution failed"));
}

#[tokio::test]
async fn path_outside_working_dir_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let result = List
        .execute(
            serde_json::json!({"path": outside.path().to_str().unwrap()}),
            &ctx_with(&tmp),
        )
        .await;
    assert!(result.is_error);
    assert!(result.content.contains("outside the working directory"));
}

#[tokio::test]
async fn includes_hidden_entries() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(".hidden"), "x").unwrap();
    let result = List.execute(serde_json::json!({}), &ctx_with(&tmp)).await;
    assert!(!result.is_error);
    assert!(result.content.contains(".hidden"));
}

#[test]
fn tool_metadata() {
    let list = List::from_toml(None);
    assert_eq!(list.name(), "list_files");
    assert_eq!(list.category(), "common");
    assert!(list.description().contains("non-recursive"));
    let params = list.parameters();
    assert_eq!(params["type"], "object");
    assert!(params["properties"]["path"].is_object());
}
