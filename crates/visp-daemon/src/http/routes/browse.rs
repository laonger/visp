use std::path::PathBuf;

use axum::Json;
use axum::extract::{Query, State};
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
