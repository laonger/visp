use super::*;
use std::path::Path;
use tempfile::tempdir;

fn test_context(dir: &Path) -> ToolContext {
    ToolContext {
        working_dir: dir.to_path_buf(),
        session_id: None,
        permission_rules: None,
        global_tx: None,
        visp_trace_id: None,
        iter_span_w3c_id: None,
    }
}

/// 集成测试的 monty 二进制路径（来自 MONTY_BIN 环境变量，未设置时跳过）
fn monty_bin() -> Option<PathBuf> {
    std::env::var("MONTY_BIN").ok().map(PathBuf::from)
}

// ── 单元测试（不需要 monty 二进制）───────────────────────────────────

#[tokio::test]
async fn test_missing_code_param() {
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(PathBuf::from("/nonexistent/monty"));
    let result = tool.execute(serde_json::json!({}), &ctx).await;
    assert!(result.is_error, "missing code should error");
    assert!(
        result.content.contains("code"),
        "should mention code, got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_empty_code() {
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(PathBuf::from("/nonexistent/monty"));
    let result = tool.execute(serde_json::json!({"code": ""}), &ctx).await;
    assert!(result.is_error, "empty code should error");
}

#[tokio::test]
async fn test_nonexistent_monty_bin() {
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(PathBuf::from("/nonexistent/monty"));
    let result = tool
        .execute(serde_json::json!({"code": "print(1)"}), &ctx)
        .await;
    assert!(result.is_error, "nonexistent monty bin should error");
}

// ── 集成测试（需要 MONTY_BIN 环境变量，未设置时跳过）────────────────

#[tokio::test]
async fn test_print_hello() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(serde_json::json!({"code": "print(\"hello\")"}), &ctx)
        .await;
    assert!(
        !result.is_error,
        "should succeed, got: {:?}",
        result.content
    );
    assert!(
        result.content.contains("hello"),
        "output should contain 'hello', got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_python_exception() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(
            serde_json::json!({"code": "raise ValueError(\"boom\")"}),
            &ctx,
        )
        .await;
    assert!(result.is_error, "exception should error");
    assert!(
        result.content.contains("boom"),
        "should mention exception message, got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_variable_computation() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(serde_json::json!({"code": "x = 21\nprint(x * 2)"}), &ctx)
        .await;
    assert!(
        !result.is_error,
        "should succeed, got: {:?}",
        result.content
    );
    assert!(
        result.content.contains("42"),
        "output should contain '42', got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_sandbox_blocks_os() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(
            serde_json::json!({"code": "import os\nprint(os.getcwd())"}),
            &ctx,
        )
        .await;
    // OS 调用被沙箱阻断：要么报错，要么输出不含真实路径
    let real_cwd = std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert!(
        result.is_error || !result.content.contains(&real_cwd),
        "OS call should be blocked, got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_files_injected_as_dict() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(
            serde_json::json!({
                "code": "print(files['js/main.js'])\nprint(len(files))",
                "files": {
                    "js/core/types.js": "export const V = 1;",
                    "js/main.js": "import { V } from './core/types.js';"
                }
            }),
            &ctx,
        )
        .await;
    assert!(
        !result.is_error,
        "should succeed, got: {:?}",
        result.content
    );
    assert!(
        result.content.contains("import { V }"),
        "files dict should contain module content, got: {:?}",
        result.content
    );
    assert!(
        result.content.contains("2"),
        "files dict should have 2 entries, got: {:?}",
        result.content
    );
}

#[tokio::test]
async fn test_files_absent_when_not_provided() {
    let Some(bin) = monty_bin() else {
        return;
    };
    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(
            serde_json::json!({"code": "try:\n    len(files)\n    print('HAS_FILES')\nexcept NameError:\n    print('NO_FILES')"}),
            &ctx,
        )
        .await;
    assert!(
        !result.is_error,
        "should succeed, got: {:?}",
        result.content
    );
    assert!(
        result.content.contains("NO_FILES"),
        "files should not be injected when absent, got: {:?}",
        result.content
    );
}

/// 端到端：用 run_python 执行沙箱版构建脚本（run_home/tools/build_inline.py），
/// 验证最小游戏被正确合并为内联单文件 index.html。
#[tokio::test]
async fn test_build_inline_end_to_end() {
    let Some(bin) = monty_bin() else {
        return;
    };
    // 读取沙箱版构建脚本内容作为 code
    let script_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../visp-web/run_home/tools/build_inline.py");
    let script = std::fs::read_to_string(&script_path).expect("build_inline.py should exist");

    let dir = tempdir().unwrap();
    let ctx = test_context(dir.path());
    let tool = RunPythonTool::new(bin);
    let result = tool
        .execute(
            serde_json::json!({
                "code": script,
                "files": {
                    "js/core/types.js": "export const VERSION = '1.0';\nexport function score() { return VERSION; }",
                    "js/main.js": "import { VERSION } from './core/types.js';\nexport function boot() {\n  console.log('boot', VERSION);\n  if (typeof window.__gameReady === 'function') window.__gameReady();\n}",
                    "__title__": "Test Game"
                }
            }),
            &ctx,
        )
        .await;
    assert!(
        !result.is_error,
        "build should succeed, got: {:?}",
        result.content
    );
    // 拓扑序：types.js 在 main.js 之前
    let types_pos = result.content.find("js/core/types.js");
    let main_pos = result.content.find("js/main.js");
    assert!(
        types_pos.is_some() && main_pos.is_some() && types_pos < main_pos,
        "modules should be topologically ordered, got: {:?}",
        result.content
    );
    // 标题、boot 入口、诊断条
    assert!(result.content.contains("<title>Test Game</title>"));
    assert!(result.content.contains("boot();"));
    assert!(result.content.contains("__gameReady"));
    // 无残留 module 语法
    assert!(
        !result.content.contains("import "),
        "no import statements should remain"
    );
    assert!(
        !result.content.contains("export "),
        "no export statements should remain"
    );
}
