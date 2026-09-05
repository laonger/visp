//! 构建产物防呆装饰器：包装通用文件工具，在结果命中本会话
//! run_esbuild 构建产物时追加提示。
//!
//! 构建域自治模块——"构建产物"这一策略知识（登记、匹配、提示文案）
//! 全部收敛于此，read_file / grep 等通用工具保持零知识。

use crate::file::ReadFile;
use crate::path::validate_path;
use crate::search::Grep;
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use visp_core::tool::{Tool, ToolContext, ToolResult, ToolType};

/// read_file 命中 run_esbuild 构建产物时的提示行
const READ_FILE_BUILT_HINT: &str = "ℹ️ 这是 run_esbuild 的构建产物（bundle 内联，改动会在下次构建时被覆盖）。要修 bug 请改源码（js/ 或 test/ 下的源文件），然后 run_esbuild 重新构建。";

/// grep 结果包含本会话构建产物时的提示行
const GREP_BUILT_HINT: &str = "ℹ️ 以上结果包含 run_esbuild 的构建产物文件（改动会被下次构建覆盖）。要修 bug 请改源码（js/ 或 test/ 下的源文件），然后 run_esbuild 重新构建。";

/// 将路径规范化为绝对路径（词法层面：拼接 working_dir、去除 "."、解析 ".."）。
/// 不做文件系统 canonicalize，避免文件不存在时失败。
fn normalize_abs_path(path: &Path, working_dir: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        working_dir.join(path)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    // macOS 下 /tmp 是 /private/tmp 的符号链接，统一 canonicalize 后比较
    out.canonicalize().unwrap_or(out)
}

/// 判断路径是否命中本会话 run_esbuild 的构建产物。
/// session_id 为 None（单测场景）时直接返回 false，完全走原逻辑。
fn is_built_outfile(session_id: Option<&str>, working_dir: &Path, path: &Path) -> bool {
    let Some(sid) = session_id else {
        return false;
    };
    let outfiles = visp_core::session_state::global().built_outfiles(sid);
    if outfiles.is_empty() {
        return false;
    }
    let target = normalize_abs_path(path, working_dir);
    outfiles
        .iter()
        .any(|o| normalize_abs_path(Path::new(o), working_dir) == target)
}

/// 从 grep/rg 输出中提取每行开头的文件路径 token。
/// rg 匹配行形如 `path:line:content`，上下文行形如 `path-line-content`；
/// 取第一个后跟数字的 ':' 或 '-' 之前的片段作为路径，避免路径本身含 '-' 时误切。
fn extract_path_tokens(output: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    for line in output.lines() {
        let line = line.trim_start();
        let bytes = line.as_bytes();
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if (b == b':' || b == b'-') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                if i > start {
                    // 形如 "12:34:file.html:1:foo" 的时间前缀会残留 "34:file.html"，
                    // 含 ':' 的段落取最后一段（即文件名部分）
                    let seg = &line[start..i];
                    let seg = match seg.rfind(':') {
                        Some(pos) => &seg[pos + 1..],
                        None => seg,
                    };
                    if !seg.is_empty() {
                        tokens.push(seg);
                    }
                }
                start = i + 1;
            }
        }
    }
    tokens
}

/// 检查 grep 输出中是否包含本会话 run_esbuild 的构建产物文件路径。
fn grep_output_hits_built_outfile(
    output: &str,
    session_id: Option<&str>,
    working_dir: &Path,
) -> bool {
    let Some(sid) = session_id else {
        return false;
    };
    let outfiles = visp_core::session_state::global().built_outfiles(sid);
    if outfiles.is_empty() {
        return false;
    }
    let built: Vec<PathBuf> = outfiles
        .iter()
        .map(|o| normalize_abs_path(Path::new(o), working_dir))
        .collect();
    extract_path_tokens(output)
        .iter()
        .any(|tok| built.contains(&normalize_abs_path(Path::new(tok), working_dir)))
}

/// 从 read_file 参数中提取待读取的路径列表（path 单文件 / paths 多文件）。
fn extract_read_paths(arguments: &serde_json::Value) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(p) = arguments.get("path").and_then(|v| v.as_str()) {
        paths.push(p.to_string());
    }
    if let Some(list) = arguments.get("paths").and_then(|v| v.as_array()) {
        for v in list {
            if let Some(p) = v.as_str() {
                paths.push(p.to_string());
            }
        }
    }
    paths
}

// ── 装饰器 ────────────────────────────────────────────────────────────────

/// read_file 装饰器：命中本会话构建产物时在输出末尾追加提示。
pub struct ArtifactAwareReadFile {
    inner: ReadFile,
}

impl ArtifactAwareReadFile {
    pub fn new(inner: ReadFile) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl Tool for ArtifactAwareReadFile {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> serde_json::Value {
        self.inner.parameters()
    }

    fn requires_approval(&self) -> bool {
        self.inner.requires_approval()
    }

    fn requires_approval_for(&self, arguments: &serde_json::Value) -> bool {
        self.inner.requires_approval_for(arguments)
    }

    fn category(&self) -> &str {
        self.inner.category()
    }

    fn tool_type(&self) -> ToolType {
        self.inner.tool_type()
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let result = self.inner.execute(arguments.clone(), context).await;
        if result.is_error {
            return result;
        }
        let paths = extract_read_paths(&arguments);
        let hits: Vec<&String> = paths
            .iter()
            .filter(|p| {
                is_built_outfile(
                    context.session_id.as_deref(),
                    &context.working_dir,
                    Path::new(p),
                )
            })
            .collect();
        if hits.is_empty() {
            return result;
        }
        let per_file = hits.len() > 1 || arguments.get("paths").is_some();
        let mut output = result.content;
        output.push('\n');
        if per_file {
            for hit in hits {
                output.push_str(&format!(
                    "ℹ️ {hit} 是 run_esbuild 的构建产物（bundle 内联，改动会在下次构建时被覆盖）。要修 bug 请改源码（js/ 或 test/ 下的源文件），然后 run_esbuild 重新构建。\n"
                ));
            }
        } else {
            output.push_str(READ_FILE_BUILT_HINT);
        }
        ToolResult::success(output)
    }
}

/// grep 装饰器：结果包含本会话构建产物时在输出末尾追加提示。
/// 对完整 stdout 判断，避免截断漏检。
pub struct ArtifactAwareGrep {
    inner: Grep,
}

impl ArtifactAwareGrep {
    pub fn new(inner: Grep) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl Tool for ArtifactAwareGrep {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> serde_json::Value {
        self.inner.parameters()
    }

    fn requires_approval(&self) -> bool {
        self.inner.requires_approval()
    }

    fn requires_approval_for(&self, arguments: &serde_json::Value) -> bool {
        self.inner.requires_approval_for(arguments)
    }

    fn category(&self) -> &str {
        self.inner.category()
    }

    fn tool_type(&self) -> ToolType {
        self.inner.tool_type()
    }

    async fn execute(&self, arguments: serde_json::Value, context: &ToolContext) -> ToolResult {
        let result = self.inner.execute(arguments, context).await;
        if result.is_error {
            return result;
        }
        if grep_output_hits_built_outfile(
            &result.content,
            context.session_id.as_deref(),
            &context.working_dir,
        ) {
            let mut output = result.content;
            output.push('\n');
            output.push_str(GREP_BUILT_HINT);
            ToolResult::success(output)
        } else {
            result
        }
    }
}

/// 供 daemon 注册：构造包装后的 read_file / grep 工具。
/// 需要访问 validate_path 等内部工具时经由本模块，file/search 无需感知。
#[allow(dead_code)]
pub fn validate_tool_path(path: &str, working_dir: &Path) -> Result<PathBuf, String> {
    validate_path(Path::new(path), working_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ctx_for(tmp: &TempDir, sid: Option<&str>) -> ToolContext {
        ToolContext {
            working_dir: tmp.path().to_path_buf(),
            session_id: sid.map(|s| s.to_string()),
            permission_rules: None,
            global_tx: None,
            visp_trace_id: None,
            iter_span_w3c_id: None,
        }
    }

    #[test]
    fn normalize_abs_path_variants() {
        let wd = Path::new("/tmp/proj");
        assert_eq!(
            normalize_abs_path(Path::new("a/b.html"), wd),
            PathBuf::from("/tmp/proj/a/b.html")
        );
        assert_eq!(
            normalize_abs_path(Path::new("./a"), wd),
            PathBuf::from("/tmp/proj/a")
        );
        assert_eq!(
            normalize_abs_path(Path::new("/tmp/proj/x/../a"), wd),
            PathBuf::from("/tmp/proj/a")
        );
        assert_eq!(
            normalize_abs_path(Path::new("/abs/a"), wd),
            PathBuf::from("/abs/a")
        );
    }

    #[test]
    fn extract_tokens_skips_time_prefix() {
        // "12:34:file.html:1:foo" 的 12:34 不应被当作路径（后跟数字）
        let out = "12:34:file.html:1:foo\nother.js:5:bar";
        let toks = extract_path_tokens(out);
        assert_eq!(toks, vec!["12", "file.html", "other.js"]);
    }

    #[tokio::test]
    async fn read_file_decorator_appends_hint() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), "<html>built</html>").unwrap();
        std::fs::write(tmp.path().join("main.js"), "x").unwrap();
        let sid = "decorator-read-hit";
        visp_core::session_state::global()
            .record_built_outfile(sid, &tmp.path().join("index.html").display().to_string());

        let tool = ArtifactAwareReadFile::new(ReadFile::default());
        let ctx = ctx_for(&tmp, Some(sid));

        let r = tool
            .execute(serde_json::json!({"path": "index.html"}), &ctx)
            .await;
        assert!(!r.is_error);
        assert!(r.content.contains(READ_FILE_BUILT_HINT));

        // 非产物文件无提示
        let r = tool
            .execute(serde_json::json!({"path": "main.js"}), &ctx)
            .await;
        assert!(!r.content.contains(READ_FILE_BUILT_HINT));

        // 其他 session 无提示
        let r = tool
            .execute(
                serde_json::json!({"path": "index.html"}),
                &ctx_for(&tmp, Some("other")),
            )
            .await;
        assert!(!r.content.contains(READ_FILE_BUILT_HINT));
    }

    #[tokio::test]
    async fn grep_decorator_appends_hint() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), "<html>built</html>").unwrap();
        let sid = "decorator-grep-hit";
        visp_core::session_state::global()
            .record_built_outfile(sid, &tmp.path().join("index.html").display().to_string());

        let tool = ArtifactAwareGrep::new(Grep::default());
        let ctx = ctx_for(&tmp, Some(sid));

        let r = tool
            .execute(
                serde_json::json!({"pattern": "built", "path": tmp.path().display().to_string()}),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "grep error: {}", r.content);
        assert!(r.content.contains(GREP_BUILT_HINT), "got: {}", r.content);
    }

    #[tokio::test]
    async fn read_file_decorator_multi_path_hint() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("test")).unwrap();
        std::fs::write(tmp.path().join("test").join("test.html"), "<html>t</html>").unwrap();
        std::fs::write(tmp.path().join("main.js"), "x").unwrap();
        let sid = "decorator-read-multi";
        visp_core::session_state::global().record_built_outfile(
            sid,
            &tmp.path()
                .join("test")
                .join("test.html")
                .display()
                .to_string(),
        );

        let tool = ArtifactAwareReadFile::new(ReadFile::default());
        let ctx = ctx_for(&tmp, Some(sid));
        let r = tool
            .execute(
                serde_json::json!({"paths": ["main.js", "test/test.html"]}),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "got: {}", r.content);
        assert!(
            r.content
                .contains("test/test.html 是 run_esbuild 的构建产物"),
            "expected per-file hint, got: {}",
            r.content
        );
        assert!(!r.content.contains("main.js 是 run_esbuild 的构建产物"));
    }

    #[tokio::test]
    async fn read_file_decorator_path_variants() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("index.html"), "<html>built</html>").unwrap();
        let sid = "decorator-read-variants";
        visp_core::session_state::global()
            .record_built_outfile(sid, &tmp.path().join("index.html").display().to_string());

        let tool = ArtifactAwareReadFile::new(ReadFile::default());
        let ctx = ctx_for(&tmp, Some(sid));

        for path in [
            "./index.html",
            "index.html",
            tmp.path().join("index.html").to_str().unwrap(),
        ] {
            let r = tool.execute(serde_json::json!({"path": path}), &ctx).await;
            assert!(!r.is_error, "path {path}: {}", r.content);
            assert!(r.content.contains(READ_FILE_BUILT_HINT), "path {path}");
        }
    }

    #[tokio::test]
    async fn decorator_passthrough_metadata() {
        let plain = ReadFile::default();
        let wrapped = ArtifactAwareReadFile::new(ReadFile::default());
        assert_eq!(plain.name(), wrapped.name());
        assert_eq!(plain.description(), wrapped.description());
        assert_eq!(plain.parameters(), wrapped.parameters());
        assert_eq!(plain.category(), wrapped.category());
        assert_eq!(plain.requires_approval(), wrapped.requires_approval());
    }

    #[tokio::test]
    async fn error_result_passthrough_without_hint() {
        let tmp = TempDir::new().unwrap();
        let sid = "decorator-err";
        visp_core::session_state::global()
            .record_built_outfile(sid, &tmp.path().join("index.html").display().to_string());
        let tool = ArtifactAwareReadFile::new(ReadFile::default());
        let ctx = ctx_for(&tmp, Some(sid));
        let r = tool
            .execute(serde_json::json!({"path": "no-such-file.html"}), &ctx)
            .await;
        assert!(r.is_error);
        assert!(!r.content.contains(READ_FILE_BUILT_HINT));
    }
}
