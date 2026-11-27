//! ZIP 打包纯函数模块。
//!
//! 将游戏项目目录递归打包为内存 ZIP 缓冲，条目路径为相对路径。

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Component, Path};
use zip::write::SimpleFileOptions;

/// 排除的路径组件名（目录/文件名，任意层级命中即跳过）。
const EXCLUDED: &[&str] = &[
    ".visp",
    ".git",
    "node_modules",
    ".codegraph",
    "target",
    ".DS_Store",
];

/// 路径任一组件名命中排除集则返回 true。
fn is_excluded(path: &Path) -> bool {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .any(|name| EXCLUDED.contains(&name))
}

fn add_dir(
    w: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
    dir: &Path,
    base: &Path,
) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("read_dir {}: {}", dir.display(), e))? {
        let entry = entry.map_err(|e| format!("read_dir entry in {}: {}", dir.display(), e))?;
        let path = entry.path();
        if is_excluded(&path) {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|e| format!("file_type {}: {}", path.display(), e))?;
        if file_type.is_dir() {
            add_dir(w, &path, base)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| format!("strip_prefix {}: {}", path.display(), e))?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let bytes = fs::read(&path).map_err(|e| format!("read {}: {}", path.display(), e))?;
            w.start_file(rel_str.as_str(), SimpleFileOptions::default())
                .map_err(|e| format!("zip start_file {}: {}", rel_str, e))?;
            w.write_all(&bytes)
                .map_err(|e| format!("zip write {}: {}", rel_str, e))?;
        }
    }
    Ok(())
}

/// 将 `project_path` 目录递归打包为 ZIP 内存缓冲（`Vec<u8>`）。
///
/// 条目路径为 `strip_prefix(project_path)` 后的相对路径（"/" 分隔）。
/// 任意层级中组件名命中排除集（`.visp`/`.git`/`node_modules`/`.codegraph`/`target`/`.DS_Store`）的路径均被跳过。
pub fn build_game_zip(project_path: &Path) -> Result<Vec<u8>, String> {
    if !project_path.is_dir() {
        return Err(format!(
            "project path is not a directory: {}",
            project_path.display()
        ));
    }
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut cursor);
        add_dir(&mut w, project_path, project_path)?;
        w.finish().map_err(|e| format!("zip finish: {}", e))?;
    }
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;
    use zip::ZipArchive;

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn zip_names(bytes: &[u8]) -> Vec<String> {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().to_string())
            .collect()
    }

    #[test]
    fn packs_files_with_relative_paths() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write_file(root, "index.html", "<html></html>");
        write_file(root, "assets/script.js", "console.log('hi')");
        write_file(root, "style.css", "body {}");

        let bytes = build_game_zip(root).unwrap();
        let mut names = zip_names(&bytes);
        names.sort();
        assert_eq!(names, vec!["assets/script.js", "index.html", "style.css"]);
    }

    #[test]
    fn excludes_ignored_paths_at_root() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write_file(root, "keep.txt", "keep");
        write_file(root, ".visp/db.sqlite", "db");
        write_file(root, ".git/config", "[core]");
        write_file(root, "node_modules/x.js", "x");
        write_file(root, ".codegraph/x", "x");
        write_file(root, "target/y", "y");
        write_file(root, ".DS_Store", "junk");

        let bytes = build_game_zip(root).unwrap();
        assert_eq!(zip_names(&bytes), vec!["keep.txt"]);
    }

    #[test]
    fn excludes_nested_ignored_dirs() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write_file(root, "app.js", "app");
        write_file(root, "assets/node_modules/z.js", "z");
        write_file(root, "src/.git/HEAD", "ref");
        write_file(root, "assets/.DS_Store", "junk");

        let bytes = build_game_zip(root).unwrap();
        assert_eq!(zip_names(&bytes), vec!["app.js"]);
    }

    #[test]
    fn entry_names_are_relative_and_clean() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write_file(root, "a/b/c.txt", "c");

        let bytes = build_game_zip(root).unwrap();
        let names = zip_names(&bytes);
        assert_eq!(names, vec!["a/b/c.txt"]);
        for name in &names {
            assert!(!name.starts_with('/'), "entry starts with '/': {name}");
            assert!(
                !name.starts_with(root.to_str().unwrap()),
                "entry has absolute prefix: {name}"
            );
            assert!(!name.contains(".."), "entry contains '..': {name}");
        }
    }

    #[test]
    fn missing_project_path_errors() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert!(build_game_zip(&missing).is_err());
    }

    #[test]
    fn empty_dir_yields_empty_zip() {
        let dir = TempDir::new().unwrap();
        let bytes = build_game_zip(dir.path()).unwrap();
        assert_eq!(zip_names(&bytes), Vec::<String>::new());
    }
}
