use async_trait::async_trait;
use regex::Regex;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::process::Command;

use visp_core::tool::{Tool, ToolContext, ToolResult};

/// 默认输出截断上限（200KB）
const DEFAULT_MAX_OUTPUT_BYTES: usize = 204800;

/// 调用 esbuild 二进制把 ES modules 打包为单个自包含 JS，并注入 HTML 模板
/// 生成 `index.html`（替代 Python `build_inline.py` 的合并步骤）。
///
/// esbuild 是独立 Go 二进制（不依赖 Node.js），由 build.rs 按平台下载并打包为
/// Tauri resource。本工具通过子进程调用它：
///   esbuild <entry> --bundle --format=iife --tree-shaking=false [--minify]
/// 捕获 stdout 得到剥离 import/export 的自包含 JS，再注入 HTML 模板
/// （CSS、诊断条、错误捕获、boot() 调用），写入 outfile。
pub struct RunEsbuildTool {
    esbuild_bin: PathBuf,
    max_output_bytes: usize,
}

impl RunEsbuildTool {
    pub fn new(esbuild_bin: PathBuf) -> Self {
        Self {
            esbuild_bin,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    pub fn from_toml(_raw: Option<&toml::Value>, esbuild_bin: PathBuf) -> Self {
        Self::new(esbuild_bin)
    }
}

#[async_trait]
impl Tool for RunEsbuildTool {
    fn name(&self) -> &str {
        "run_esbuild"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "Bundle ES modules into a single self-contained index.html using esbuild. \
         Takes an entry JS file (e.g. js/main.js), bundles it with --format=iife \
         (stripping import/export), injects the result into an HTML template \
         (CSS, diagnostic bar, error capture, boot() call), and writes the output \
         file. Requires the game modules to use real ES module imports. \
         No Node.js required (esbuild is a standalone binary)."
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "entry": {
                    "type": "string",
                    "description": "Entry JS file path (relative to project root), e.g. js/main.js. Must import all game modules."
                },
                "outfile": {
                    "type": "string",
                    "description": "Output HTML file path (relative to project root), e.g. index.html."
                },
                "title": {
                    "type": "string",
                    "description": "Optional <title> for the generated HTML (default: Web Game)."
                },
                "minify": {
                    "type": "boolean",
                    "description": "Whether to minify the bundled JS (default: false)."
                },
                "test": {
                    "type": "boolean",
                    "description": "Whether to build a test page (test/test.html) instead of the game index.html. When true, uses the test HTML template (results panel, run() entry) and defaults outfile to test/test.html (default: false)."
                }
            },
            "required": ["entry", "outfile"]
        })
    }

    fn requires_approval_for(&self, _arguments: &serde_json::Value) -> bool {
        // 构建工具，默认不审批
        false
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let entry = match arguments.get("entry").and_then(|v| v.as_str()) {
            Some(e) if !e.trim().is_empty() => e,
            _ => return ToolResult::error("Missing required parameter: entry"),
        };
        let outfile = match arguments.get("outfile").and_then(|v| v.as_str()) {
            Some(o) if !o.trim().is_empty() => o,
            _ => return ToolResult::error("Missing required parameter: outfile"),
        };
        let minify = arguments
            .get("minify")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // test 模式：显式 test 参数优先；否则根据 outfile 路径自动推断
        // （outfile 以 test/ 开头 → 测试页）。避免 agent 忘记传 test:true
        // 导致测试页用了 boot() 入口而报 ReferenceError。
        let is_test = arguments
            .get("test")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| is_test_outfile(outfile));
        let title = arguments
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(if is_test { "逻辑测试" } else { "Web Game" });

        if self.esbuild_bin.as_os_str().is_empty() {
            return ToolResult::error(
                "esbuild binary not configured; run_esbuild tool is unavailable",
            );
        }

        // 解析入口为绝对路径（相对项目根）
        let entry_path = resolve_project_path(&context.working_dir, entry);
        let out_path = resolve_project_path(&context.working_dir, outfile);

        // 调用 esbuild 生成 JS bundle（捕获 stdout）
        let mut cmd = Command::new(&self.esbuild_bin);
        cmd.arg(&entry_path)
            .arg("--bundle")
            .arg("--format=iife")
            .arg("--tree-shaking=false")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if minify {
            cmd.arg("--minify");
        }

        let output = match cmd.output().await {
            Ok(o) => o,
            Err(e) => {
                return ToolResult::error(format!("failed to run esbuild: {e}"));
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return ToolResult::error(format!(
                "esbuild failed ({}): {}\n\
                 Hint: this is usually a JS syntax error or unresolved import in the bundled \
                 modules. Fix the reported file:line, then rebuild.",
                output.status,
                truncate(&stderr, self.max_output_bytes)
            ));
        }

        let bundle = String::from_utf8_lossy(&output.stdout).to_string();
        if bundle.trim().is_empty() {
            return ToolResult::error("esbuild produced empty output");
        }

        // 注入 HTML 模板并写文件（自动创建输出目录，避免 test/ 目录不存在报错）
        let html = build_html(&bundle, title, is_test);
        if let Some(parent) = out_path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            return ToolResult::error(format!(
                "failed to create output dir {}: {e}",
                parent.display()
            ));
        }
        if let Err(e) = std::fs::write(&out_path, &html) {
            return ToolResult::error(format!("failed to write {}: {e}", out_path.display()));
        }
        // 登记构建产物（供 read_file/grep 识别"这是构建产物"）
        if let Some(sid) = context.session_id.as_deref() {
            visp_core::session_state::global()
                .record_built_outfile(sid, &out_path.display().to_string());
        }

        let size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
        let mut msg = format!(
            "written: {} ({} bytes, {} modules bundled)",
            out_path.display(),
            size,
            bundle.lines().count()
        );
        // 静态校验产物 HTML 的 DOM id 悬空引用（不执行代码）。连续 3 次检测到违规则阻断构建
        // （历史教训：警告通道被 agent 无视，连续 11 次警告后运行时 TypeError 黑屏）。
        let dangling_ids = check_dom_contract(&html, &bundle);
        if dangling_ids.is_empty() {
            if let Some(sid) = context.session_id.as_deref() {
                visp_core::session_state::global().reset_contract_streak(sid);
            }
        } else {
            let streak = context
                .session_id
                .as_deref()
                .map(|sid| visp_core::session_state::global().bump_contract_streak(sid))
                .unwrap_or(1);
            if streak >= 3 {
                return ToolResult::error(format!(
                    "DOM 契约违规已连续 {streak} 次构建检测到：代码引用了产物中不存在的元素 id {}（运行时将得到 null，可能引发 TypeError 黑屏）。请先修正源码中的 getElementById/querySelector 引用再重新构建，禁止继续预览/测试流程。",
                    dangling_ids
                        .iter()
                        .map(|id| format!("\"{id}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for id in &dangling_ids {
                msg.push_str(&format!(
                    "\n⚠ DOM 契约警告: 代码引用了产物中不存在的元素 id \"{id}\"（运行时将得到 null，可能引发 TypeError 黑屏）。模板提供的 canvas id 是 \"game\"，请修正代码中的 id 引用。（第 {streak} 次警告，连续 3 次将阻断构建流程）"
                ));
            }
        }
        // 测试页专项校验：上报协议 + window.run 暴露（f46/f48 教训：runner 自写漏上报 → 测试结果永远拿不到）
        if is_test {
            for w in check_test_contract(&bundle) {
                msg.push_str(&format!("\n⚠ 测试契约警告: {w}"));
            }
        } else {
            // 游戏页专项校验：boot 全局暴露（f21/f49 教训：esbuild IIFE 打包后 boot 不在全局 → 模板调用报 ReferenceError 黑屏）
            for w in check_boot_contract(&bundle) {
                msg.push_str(&format!("\n⚠ 构建契约警告: {w}"));
            }
        }
        ToolResult::success(msg)
    }
}

/// 根据 outfile 路径推断是否为测试页（outfile 以 test/ 开头）。
fn is_test_outfile(outfile: &str) -> bool {
    outfile.trim_start_matches("./").starts_with("test/")
}

/// 把相对项目根的路径解析为绝对路径。
fn resolve_project_path(working_dir: &std::path::Path, rel: &str) -> PathBuf {
    let p = PathBuf::from(rel);
    if p.is_absolute() {
        p
    } else {
        working_dir.join(p)
    }
}

/// 截断超长输出（按 char 边界截断，避免多字节 UTF-8 字符处 panic）。
fn truncate(content: &str, max_bytes: usize) -> String {
    if content.len() > max_bytes {
        let mut end = max_bytes;
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        let truncated = &content[..end];
        format!(
            "{}\n... [output truncated at {} bytes]",
            truncated, max_bytes
        )
    } else {
        content.to_string()
    }
}

/// HTML 转义（顺序：先 & 再 < > " '）。
fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// 生成完整 HTML：CSS + 诊断条 + 错误捕获 + 内联 bundle + 入口调用。
///
/// `is_test` 为 true 时生成测试页模板（额外 `#results` 面板、`run()` 入口），
/// 否则生成游戏页模板（`boot()` 入口）。
fn build_html(bundle: &str, title: &str, is_test: bool) -> String {
    let title = escape_html(title);
    let entry = if is_test { "run();" } else { "boot();" };
    let extra_css = if is_test {
        r#"    pre#results {
      position: fixed; inset: auto 0 0 0; max-height: 45vh; overflow: auto;
      margin: 0; padding: 10px 14px; background: rgba(0,0,0,.88);
      color: #9fffb0; font: 12px/1.5 ui-monospace,Menlo,monospace;
      white-space: pre-wrap; z-index: 3000; pointer-events: auto;
      text-align: left; border-top: 2px solid #444;
    }
"#
    } else {
        ""
    };
    let extra_body = if is_test {
        r#"  <pre id="results">测试运行中…</pre>
"#
    } else {
        ""
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no, viewport-fit=cover">
  <title>{title}</title>
  <style>
    html, body {{
      margin: 0;
      height: 100%;
      background: #000;
      overflow: hidden;
      overscroll-behavior: none;
    }}
    body {{
      display: flex;
      align-items: center;
      justify-content: center;
    }}
    canvas#game {{
      display: block;
      touch-action: none;
      image-rendering: pixelated;
      background: #000;
    }}
{extra_css}  </style>
</head>
<body>
  <div id="diag" style="position:fixed;inset:auto 0 0 0;padding:8px 12px;background:rgba(0,0,0,.85);color:#ffd75e;font:12px/1.6 ui-monospace,Menlo,monospace;z-index:9999;white-space:pre-wrap;pointer-events:none;text-align:left;">
    页面 HTML 已加载 — 协议: <span id="diag_proto"></span> — 等待模块启动…
  </div>
  <script>
    (function () {{
      var el = document.getElementById('diag');
      var proto = document.getElementById('diag_proto');
      if (proto) proto.textContent = location.protocol + '//' + (location.host || '(file)');
      function log(msg) {{ if (el) el.textContent = msg; }}
      window.addEventListener('error', function (e) {{
        if (e && e.message) {{
          log('⛔ 错误: ' + e.message + (e.filename ? ' @ ' + e.filename + ':' + e.lineno : ''));
        }} else if (e && e.target && e.target.tagName === 'SCRIPT') {{
          log('⛔ 脚本加载失败: ' + (e.target.src || '(内联)'));
        }}
      }}, true);
      window.__gameReady = function () {{
        if (el) el.style.display = 'none';
      }};
    }})();
  </script>
  <canvas id="game"></canvas>
{extra_body}  <script>
{bundle}
/* ===== 入口 ===== */
{entry}
  </script>
</body>
</html>
"#
    )
}

/// 静态校验测试页 bundle 的关键契约（不执行代码）：
/// 1. **上报协议**：必须调用 `window.__vispReportTestResults`（runner 跑完测试后上报结果；
///    缺失则 get_test_results 永远无结果/超时——f46/f48 教训：主 agent 自写 runner 漏上报，16 次 timeout）
/// 2. **run 暴露**：必须暴露 `window.run`（测试模板末尾调用 `run()`；缺失报 `run is not defined` 崩溃——f34/f46 教训）
///
/// 返回警告列表（缺失项），校验正常返回空。
fn check_test_contract(bundle: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    if !bundle.contains("__vispReportTestResults") {
        warnings.push(
            "测试页 bundle 缺少上报协议：未调用 `window.__vispReportTestResults`（runner 应复制标准模板 \
             run_home/tools/test-runner.js，跑完测试后上报 passed/failed，否则 get_test_results 永远超时）"
                .to_string(),
        );
    }
    if !bundle.contains("window.run") {
        warnings.push(
            "测试页 bundle 缺少 `window.run` 暴露：测试模板末尾调用 `run()`，IIFE 打包后 `run` 不在全局 \
             作用域会报 `ReferenceError: Can't find variable: run` 崩溃（runner 应暴露 `window.run = runTests`）"
                .to_string(),
        );
    }
    warnings
}

/// 静态校验游戏页 bundle 的 boot 契约（不执行代码）：
/// 必须暴露 `window.boot`（esbuild IIFE 打包后 `boot` 不在全局作用域，模板末尾调用 `boot()` 会报
/// `ReferenceError: Can't find variable: boot` 黑屏——f21/f49 教训）。主入口（js/main.js）末尾应写 `window.boot = boot`。
/// 返回警告列表（缺失项），校验正常返回空。
fn check_boot_contract(bundle: &str) -> Vec<String> {
    if bundle.contains("window.boot") {
        Vec::new()
    } else {
        vec![
            "游戏页 bundle 缺少 `window.boot` 暴露：esbuild IIFE 打包后 `boot` 不在全局作用域，模板末尾调用 `boot()` \
             会报 `ReferenceError: Can't find variable: boot` 导致黑屏。请在 js/main.js 末尾写 `window.boot = boot;` \
             （同时确认 `window.__gameReady` 已调用隐藏诊断条）"
                .to_string(),
        ]
    }
}

/// 静态校验产物 HTML 中的 DOM id 悬空引用（不执行代码）。
///
/// 「存在的 id」= HTML 静态 `id="..."` 属性 ∪ bundle 中 JS 动态创建的 id
/// （`id: 'x'`、`.id = 'x'`、`id = 'x'`、`setAttribute('id', 'x')`）；
/// 「引用的 id」= `getElementById('x')` / `querySelector('#x')`（复合选择器取首个 # 后的 token）。
/// 返回悬空 id 列表（引用集合 − 存在集合）。校验失败（正则编译异常）时返回空列表，
/// 静默跳过校验，不阻断构建。
fn check_dom_contract(html: &str, bundle: &str) -> Vec<String> {
    let Some(existing) = collect_existing_ids(html, bundle) else {
        return Vec::new();
    };
    let Some(referenced) = collect_referenced_ids(html) else {
        return Vec::new();
    };
    referenced.difference(&existing).cloned().collect()
}

/// 用正则提取所有捕获组 1；正则编译失败返回 None（调用方静默跳过校验）。
fn extract_ids(pattern: &str, text: &str) -> Option<Vec<String>> {
    let re = Regex::new(pattern).ok()?;
    Some(re.captures_iter(text).map(|c| c[1].to_string()).collect())
}

/// 收集产物中「存在的 id」：HTML 静态属性 + bundle 中 JS 动态创建。
fn collect_existing_ids(html: &str, bundle: &str) -> Option<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    // HTML 静态属性形式
    for pat in [r#"id="([^"]+)""#, r#"id='([^']+)'"#] {
        for id in extract_ids(pat, html)? {
            set.insert(id);
        }
    }
    // JS 动态创建：对象字面量 / 赋值 / setAttribute
    for pat in [
        r#"id:\s*['"]([^'"]+)['"]"#,
        r#"\.id\s*=\s*['"]([^'"]+)['"]"#,
        r#"id\s*=\s*['"]([^'"]+)['"]"#,
        r#"setAttribute\(\s*['"]id['"]\s*,\s*['"]([^'"]+)['"]\s*\)"#,
    ] {
        for id in extract_ids(pat, bundle)? {
            set.insert(id);
        }
    }
    Some(set)
}

/// 收集产物中「引用的 id」：getElementById / querySelector(#id)。
fn collect_referenced_ids(html: &str) -> Option<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for pat in [
        r#"getElementById\(\s*['"]([^'"]+)['"]\s*\)"#,
        r#"querySelector\(\s*['"]#([a-zA-Z0-9_-]+)['"]\s*\)"#,
    ] {
        for id in extract_ids(pat, html)? {
            set.insert(id);
        }
    }
    Some(set)
}

#[cfg(test)]
#[path = "esbuild_tests.rs"]
mod tests;
