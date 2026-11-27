use std::path::{Path as StdPath, PathBuf};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::http::AppState;

#[derive(Deserialize)]
pub struct BrowseParams {
    /// 要浏览的目录路径，缺省为用户 home 目录
    path: Option<String>,
}

#[derive(Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Serialize)]
pub struct BrowseResult {
    pub current: String,
    pub parent: Option<String>,
    pub entries: Vec<DirEntry>,
}

/// 浏览文件系统目录，返回子目录列表（仅目录，不返回文件）
pub async fn browse(
    State(_state): State<AppState>,
    Query(params): Query<BrowseParams>,
) -> Result<Json<BrowseResult>, (StatusCode, String)> {
    let path = match params.path {
        Some(ref p) if !p.is_empty() => PathBuf::from(p),
        _ => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
    };

    // 安全检查：路径必须存在且为目录
    if !path.exists() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("path not found: {}", path.display()),
        ));
    }
    if !path.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("not a directory: {}", path.display()),
        ));
    }

    let mut entries: Vec<DirEntry> = Vec::new();

    let read_dir =
        std::fs::read_dir(&path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    for entry in read_dir.flatten() {
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        // 只返回目录（和符号链接目录）
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            // 跳过隐藏目录（以 . 开头）
            if name.starts_with('.') {
                continue;
            }
            let full_path = entry.path().to_string_lossy().to_string();
            entries.push(DirEntry {
                name,
                path: full_path,
                is_dir: true,
            });
        }
    }

    entries.sort_by_key(|a| a.name.to_lowercase());

    let parent = path.parent().map(|p| p.to_string_lossy().to_string());

    Ok(Json(BrowseResult {
        current: path.to_string_lossy().to_string(),
        parent,
        entries,
    }))
}

// ---------- 项目内文件浏览 ----------

#[derive(Deserialize)]
pub struct FilesParams {
    /// 相对路径（相对项目根），缺省为项目根
    path: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct ProjectFileEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize)]
pub struct ProjectFilesResult {
    pub current: String,
    pub parent: String,
    pub entries: Vec<ProjectFileEntry>,
}

/// 条目类型：目录 / 文本 / 图片 / 其他
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    Text,
    Image,
    Other,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Dir => "dir",
            Kind::Text => "text",
            Kind::Image => "image",
            Kind::Other => "other",
        }
    }
}

/// 按扩展名分类条目类型（无扩展名视为目录名）
fn classify_kind(name: &str) -> Kind {
    match StdPath::new(name).extension().and_then(|e| e.to_str()) {
        Some("js") | Some("mjs") | Some("html") | Some("htm") | Some("md") | Some("markdown")
        | Some("css") | Some("json") | Some("txt") => Kind::Text,
        Some("png") | Some("jpg") | Some("jpeg") | Some("gif") | Some("svg") | Some("webp") => {
            Kind::Image
        }
        Some(_) => Kind::Other,
        None => Kind::Dir,
    }
}

/// 隐藏文件/目录：以 `.` 开头
fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// 排序：目录在前、文件在后，各自按名称小写排序
fn sort_entries(entries: &mut [ProjectFileEntry]) {
    entries.sort_by(|a, b| {
        let a_dir = a.kind == "dir";
        let b_dir = b.kind == "dir";
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// 将相对路径解析到 root 内：canonicalize 后校验 starts_with(canonical(root))。
/// 空串/"/" 视为项目根；绝对路径、不存在、越界均返回 Err。
fn resolve_within(root: &StdPath, rel: &str) -> Result<PathBuf, ()> {
    let canon_root = root.canonicalize().map_err(|_| ())?;
    if rel.is_empty() || rel == "/" {
        return Ok(canon_root);
    }
    if StdPath::new(rel).is_absolute() {
        return Err(());
    }
    let canon_target = canon_root.join(rel).canonicalize().map_err(|_| ())?;
    if canon_target.starts_with(&canon_root) {
        Ok(canon_target)
    } else {
        Err(())
    }
}

/// 浏览会话项目目录，返回目录 + 文件条目（锁定在 project_path 内）。
///
/// GET /api/sessions/{id}/files?path=<相对路径>
/// path 缺省为项目根；必须是相对 project_path 的相对路径。
pub async fn files(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(params): Query<FilesParams>,
) -> Result<Json<ProjectFilesResult>, (StatusCode, String)> {
    // 查找会话拿到 project_path
    let session = state
        .session_mgr
        .get(&session_id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    let project_path = session.project_path.clone();
    drop(session);

    let rel = params.path.unwrap_or_default();

    let canon_project = project_path
        .canonicalize()
        .map_err(|_| (StatusCode::NOT_FOUND, "project path not found".into()))?;

    // 解析并校验目标路径（越界/绝对路径 → 403；不存在 → 404）
    let target = match resolve_within(&canon_project, &rel) {
        Ok(t) => t,
        Err(_) => {
            let raw = if rel.is_empty() || rel == "/" {
                canon_project.clone()
            } else {
                canon_project.join(&rel)
            };
            if !raw.exists() {
                return Err((StatusCode::NOT_FOUND, format!("path not found: {rel}")));
            }
            return Err((
                StatusCode::FORBIDDEN,
                "path outside project directory".into(),
            ));
        }
    };

    if !target.is_dir() {
        return Err((StatusCode::BAD_REQUEST, format!("not a directory: {rel}")));
    }

    // 枚举目录内容
    let mut entries: Vec<ProjectFileEntry> = Vec::new();
    let read_dir = std::fs::read_dir(&target)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // 跳过隐藏文件/目录（以 . 开头）
        if is_hidden(&name) {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        let kind = if file_type.is_dir() {
            Kind::Dir
        } else if file_type.is_file() {
            // 无扩展名文件不能当作目录，降级为 other
            match classify_kind(&name) {
                Kind::Dir => Kind::Other,
                k => k,
            }
        } else {
            // 符号链接等特殊类型跳过
            continue;
        };
        let rel_path = entry
            .path()
            .strip_prefix(&canon_project)
            .unwrap_or(&target)
            .to_string_lossy()
            .to_string();
        entries.push(ProjectFileEntry {
            name,
            path: rel_path,
            kind: kind.as_str().to_string(),
        });
    }

    sort_entries(&mut entries);

    // current/parent 为相对项目根的路径字符串（根为 ""）
    let current = target
        .strip_prefix(&canon_project)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let parent = target
        .parent()
        .filter(|p| p.starts_with(&canon_project))
        .map(|p| {
            p.strip_prefix(&canon_project)
                .unwrap_or(StdPath::new(""))
                .to_string_lossy()
                .to_string()
        })
        .unwrap_or_default();

    Ok(Json(ProjectFilesResult {
        current,
        parent,
        entries,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::sync::RwLock;
    use visp_agent::orchestrator::{CancelSignal, ClientMessage};
    use visp_config::LlmConfig;
    use visp_core::session::{InMemorySessionStore, SessionManager};
    use visp_mcp::manager::McpManager;

    use crate::http::PendingCaptures;
    use crate::http::PendingQueries;
    use crate::http::event_hub::EventHub;

    // ---------- classify_kind ----------

    #[test]
    fn classify_basic_kinds() {
        assert_eq!(classify_kind("main.js"), Kind::Text);
        assert_eq!(classify_kind("logo.png"), Kind::Image);
        assert_eq!(classify_kind("src"), Kind::Dir);
        assert_eq!(classify_kind("data.bin"), Kind::Other);
    }

    #[test]
    fn classify_text_extensions() {
        for name in [
            "main.js",
            "main.mjs",
            "index.html",
            "index.htm",
            "readme.md",
            "readme.markdown",
            "style.css",
            "data.json",
            "notes.txt",
        ] {
            assert_eq!(classify_kind(name), Kind::Text, "expected {name} -> text");
        }
    }

    #[test]
    fn classify_image_extensions() {
        for name in ["a.png", "a.jpg", "a.jpeg", "a.gif", "a.svg", "a.webp"] {
            assert_eq!(classify_kind(name), Kind::Image, "expected {name} -> image");
        }
    }

    #[test]
    fn classify_unknown_is_other() {
        assert_eq!(classify_kind("data.bin"), Kind::Other);
        assert_eq!(classify_kind("a.b.c"), Kind::Other);
        // 无扩展名视为目录名
        assert_eq!(classify_kind("Makefile"), Kind::Dir);
    }

    // ---------- is_hidden ----------

    #[test]
    fn hidden_names_detected() {
        assert!(is_hidden(".git"));
        assert!(is_hidden(".DS_Store"));
        assert!(is_hidden(".env"));
        assert!(!is_hidden("src"));
        assert!(!is_hidden("main.js"));
        assert!(!is_hidden("a.b"));
    }

    // ---------- sort_entries ----------

    #[test]
    fn sort_dirs_first_then_files_case_insensitive() {
        let mut entries = vec![
            ProjectFileEntry {
                name: "b.txt".into(),
                path: "b.txt".into(),
                kind: "text".into(),
            },
            ProjectFileEntry {
                name: "A.txt".into(),
                path: "A.txt".into(),
                kind: "text".into(),
            },
            ProjectFileEntry {
                name: "Zdir".into(),
                path: "Zdir".into(),
                kind: "dir".into(),
            },
            ProjectFileEntry {
                name: "adir".into(),
                path: "adir".into(),
                kind: "dir".into(),
            },
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["adir", "Zdir", "A.txt", "b.txt"]);
    }

    // ---------- resolve_within ----------

    #[test]
    fn resolve_within_root_and_subdir_ok() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        let canon_root = tmp.path().canonicalize().unwrap();

        // 空/根路径 → 项目根
        assert_eq!(resolve_within(tmp.path(), "").unwrap(), canon_root);
        assert_eq!(resolve_within(tmp.path(), "/").unwrap(), canon_root);
        // 根内子目录
        assert_eq!(
            resolve_within(tmp.path(), "src").unwrap(),
            canon_root.join("src")
        );
    }

    #[test]
    fn resolve_within_blocks_escape_and_absolute() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        let root = tmp.path();

        // 越界：../ 与嵌套越界
        assert!(resolve_within(root, "../").is_err());
        assert!(resolve_within(root, "src/../../").is_err());
        // 绝对路径被拒绝
        assert!(resolve_within(root, "/etc").is_err());
        assert!(resolve_within(root, root.to_str().unwrap()).is_err());
        // 不存在 → Err
        assert!(resolve_within(root, "nope").is_err());
    }

    // ---------- files handler 集成 ----------

    fn test_state(session_mgr: Arc<SessionManager>) -> AppState {
        let (_event_tx, event_rx) =
            tokio::sync::mpsc::channel::<visp_core::agent::AgentEventFrame>(16);
        let pending: PendingQueries = Arc::new(Mutex::new(HashMap::new()));
        let (client_tx, _client_rx) = tokio::sync::mpsc::channel::<ClientMessage>(64);
        let (cancel_tx, _cancel_rx) = tokio::sync::mpsc::channel::<CancelSignal>(64);
        AppState {
            session_mgr,
            client_tx,
            cancel_tx,
            event_hub: EventHub::new(event_rx, pending.clone(), PendingCaptures::default()),
            pending_queries: pending,
            pending_captures: PendingCaptures::default(),
            model_configs: Arc::new(Vec::new()),
            available_models: Arc::new(Vec::new()),
            model_config_keys: Arc::new(Vec::new()),
            default_llm_config_extra: Arc::new(HashMap::new()),
            codegraphs: Arc::new(RwLock::new(HashMap::new())),
            start_time: std::time::Instant::now(),
            mcp_manager: Arc::new(McpManager::new(Vec::new())),
            publish_upload_url: None,
            ggp_base_url: None,
            ggp_timeout_secs: 5,
            ggp_cache_secs: 300,
            update_cache: Arc::new(Mutex::new(None)),
            test_results: visp_core::new_test_results_store(),
            js_errors: visp_core::new_js_error_store(),
        }
    }

    fn project_with_files() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("main.js"), "hi").unwrap();
        std::fs::write(tmp.path().join("logo.png"), b"png").unwrap();
        std::fs::write(tmp.path().join("data.bin"), b"bin").unwrap();
        std::fs::write(tmp.path().join(".hidden"), "x").unwrap();
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        tmp
    }

    #[tokio::test]
    async fn files_lists_sorted_entries_at_root() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let tmp = project_with_files();
        let session_mgr = Arc::new(SessionManager::new(InMemorySessionStore::new()));
        let session = session_mgr
            .create(tmp.path(), LlmConfig::default())
            .unwrap();
        let app = crate::http::routes::build_router(test_state(session_mgr));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/sessions/{}/files", session.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body: ProjectFilesResult = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body.current, "");
        assert_eq!(body.parent, "");
        let names: Vec<&str> = body.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["src", "data.bin", "logo.png", "main.js"]);
        assert_eq!(body.entries[0].kind, "dir");
        assert_eq!(body.entries[1].kind, "other");
        assert_eq!(body.entries[2].kind, "image");
        assert_eq!(body.entries[3].kind, "text");
    }

    #[tokio::test]
    async fn files_enters_subdir_and_tracks_current_parent() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let tmp = project_with_files();
        let session_mgr = Arc::new(SessionManager::new(InMemorySessionStore::new()));
        let session = session_mgr
            .create(tmp.path(), LlmConfig::default())
            .unwrap();
        let app = crate::http::routes::build_router(test_state(session_mgr));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/sessions/{}/files?path=src", session.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body: ProjectFilesResult = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body.current, "src");
        assert_eq!(body.parent, "");
    }

    #[tokio::test]
    async fn files_blocks_traversal_and_missing() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let tmp = project_with_files();
        let session_mgr = Arc::new(SessionManager::new(InMemorySessionStore::new()));
        let session = session_mgr
            .create(tmp.path(), LlmConfig::default())
            .unwrap();
        let app = crate::http::routes::build_router(test_state(session_mgr));

        // 路径穿越 → 403
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!(
                        "/api/sessions/{}/files?path=..%2F..%2F",
                        session.id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 不存在 → 404
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/sessions/{}/files?path=missing", session.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // 非目录 → 400
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/sessions/{}/files?path=main.js", session.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // 会话不存在 → 404
        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/sessions/nope/files")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
