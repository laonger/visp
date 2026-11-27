use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs as unix_fs;
#[cfg(windows)]
use std::os::windows::fs as windows_fs;
use tempfile::TempDir;

#[test]
fn test_valid_path() {
    let tmp = TempDir::new().unwrap();
    let working_dir = tmp.path();
    let file_path = working_dir.join("test.txt");
    fs::write(&file_path, "hello").unwrap();

    let result = validate_path(Path::new("test.txt"), working_dir);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), fs::canonicalize(&file_path).unwrap());
}

#[test]
fn test_parent_traversal_rejected() {
    let tmp = TempDir::new().unwrap();
    let working_dir = tmp.path();

    let result = validate_path(Path::new("../outside"), working_dir);
    assert!(result.is_err());
}

#[test]
fn test_symlink_bypass_rejected() {
    let tmp = TempDir::new().unwrap();
    let working_dir = tmp.path();

    // 在 working_dir 外创建一个目录
    let outside_dir = TempDir::new().unwrap();

    // 在 working_dir 内创建指向外部的符号链接
    let link_path = working_dir.join("evil_link");
    #[cfg(unix)]
    unix_fs::symlink(outside_dir.path(), &link_path).unwrap();
    #[cfg(windows)]
    if let Err(error) = windows_fs::symlink_dir(outside_dir.path(), &link_path) {
        // ERROR_PRIVILEGE_NOT_HELD (1314) doesn't map to PermissionDenied
        // through io::ErrorKind, so match the raw OS code as well.
        if error.kind() == std::io::ErrorKind::PermissionDenied
            || error.raw_os_error() == Some(1314)
        {
            // Creating symlinks requires Developer Mode or elevated rights on
            // some Windows installations. The validation itself is covered
            // whenever the host permits creating the fixture.
            return;
        }
        panic!("failed to create test symlink: {error}");
    }

    let result = validate_path(Path::new("evil_link"), working_dir);
    assert!(result.is_err());
}
