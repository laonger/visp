//! 封面查找纯函数：在游戏项目目录自动查找封面图。

use std::fs;
use std::path::{Path, PathBuf};

/// 封面图大小上限（10MB）。超过视为未命中。
pub const MAX_COVER_SIZE: u64 = 10 * 1024 * 1024;

/// 封面候选目录（相对项目根，各查一层，不递归）。
const COVER_DIRS: [&str; 5] = ["", "assets", "images", "img", "public"];

/// 封面候选文件名（大小写不敏感，按优先级排序）。
const COVER_FILES: [&str; 5] = ["cover.png", "cover.jpg", "cover.jpeg", "cover.webp", "cover.gif"];

/// 在项目目录查找封面图。返回命中文件的 PathBuf；未找到返回 None。
///
/// 双重优先级：先按目录序，再按文件名序。文件名大小写不敏感
/// （枚举目录内容做大小写无关匹配，兼容大小写敏感/不敏感文件系统）。
/// 命中但大小超限视为未命中，继续找下一个候选。
pub fn find_cover(project_path: &Path) -> Option<PathBuf> {
    for dir in COVER_DIRS {
        let dir_path = if dir.is_empty() {
            project_path.to_path_buf()
        } else {
            project_path.join(dir)
        };
        // 目录不存在/不可读 → 跳过该候选目录
        let Ok(entries) = fs::read_dir(&dir_path) else {
            continue;
        };
        let names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        for file in COVER_FILES {
            if let Some(actual) = names.iter().find(|n| n.eq_ignore_ascii_case(file)) {
                let candidate = dir_path.join(actual);
                if let Ok(meta) = fs::metadata(&candidate)
                    && meta.is_file()
                    && meta.len() <= MAX_COVER_SIZE
                {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// 构造临时项目目录，按 (相对路径, 字节数) 写入文件；返回项目根。
    fn make_project(files: &[(&str, u64)]) -> PathBuf {
        let dir = tempdir().expect("创建临时目录失败");
        for (rel, size) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("创建父目录失败");
            }
            let f = fs::File::create(&path).expect("创建文件失败");
            // 用稀疏文件快速制造任意大小（含超限大文件）
            f.set_len(*size).expect("设置文件大小失败");
        }
        // keep() 直接消费 TempDir 并返回其路径（防止测试后目录被自动删除）
        dir.keep()
    }

    /// 返回项目根下的相对路径，方便断言。
    fn rel(root: &Path, path: &Path) -> String {
        path.strip_prefix(root)
            .expect("结果应在项目目录内")
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn root_cover_png() {
        let root = make_project(&[("cover.png", 10)]);
        let found = find_cover(&root);
        assert_eq!(found.map(|p| rel(&root, &p)), Some("cover.png".into()));
    }

    #[test]
    fn root_cover_png_uppercase() {
        let root = make_project(&[("cover.PNG", 10)]);
        let found = find_cover(&root);
        // 大小写不敏感命中；实际返回路径的大小写取决于文件系统，统一用小写断言
        assert_eq!(
            found.map(|p| rel(&root, &p).to_lowercase()),
            Some("cover.png".into())
        );
    }

    #[test]
    fn assets_cover_jpg() {
        let root = make_project(&[("assets/cover.jpg", 10)]);
        let found = find_cover(&root);
        assert_eq!(
            found.map(|p| rel(&root, &p)),
            Some("assets/cover.jpg".into())
        );
    }

    #[test]
    fn root_beats_assets() {
        let root = make_project(&[("cover.png", 10), ("assets/cover.png", 10)]);
        let found = find_cover(&root);
        assert_eq!(found.map(|p| rel(&root, &p)), Some("cover.png".into()));
    }

    #[test]
    fn png_beats_jpg_in_same_dir() {
        let root = make_project(&[("cover.png", 10), ("cover.jpg", 10)]);
        let found = find_cover(&root);
        assert_eq!(found.map(|p| rel(&root, &p)), Some("cover.png".into()));
    }

    #[test]
    fn no_cover() {
        let root = make_project(&[("readme.txt", 10), ("assets/sprite.png", 10)]);
        assert_eq!(find_cover(&root), None);
    }

    #[test]
    fn oversized_cover_rejected() {
        let root = make_project(&[("cover.png", MAX_COVER_SIZE + 1)]);
        assert_eq!(find_cover(&root), None);
    }

    #[test]
    fn oversized_root_falls_back_to_assets() {
        let root = make_project(&[
            ("cover.png", MAX_COVER_SIZE + 1),
            ("assets/cover.jpg", 10),
        ]);
        let found = find_cover(&root);
        assert_eq!(
            found.map(|p| rel(&root, &p)),
            Some("assets/cover.jpg".into())
        );
    }

    #[test]
    fn unsupported_extension() {
        let root = make_project(&[("cover.bmp", 10)]);
        assert_eq!(find_cover(&root), None);
    }

    #[test]
    fn nonexistent_project() {
        let root = make_project(&[("cover.png", 10)]);
        let ghost = root.join("does-not-exist");
        assert_eq!(find_cover(&ghost), None);
    }
}
