use super::*;

#[test]
fn build_html_includes_bundle_and_boot() {
    let html = build_html("console.log('hi');", "My Game", false);
    assert!(html.contains("<title>My Game</title>"));
    assert!(html.contains("console.log('hi');"));
    assert!(html.contains("boot();"));
    assert!(html.contains("__gameReady"));
    assert!(html.contains("diag"));
}

#[test]
fn build_html_test_mode_uses_run_entry_and_results_panel() {
    let html = build_html("run();", "Tests", true);
    assert!(html.contains("run();"));
    assert!(!html.contains("boot();"));
    assert!(html.contains("pre#results"));
    assert!(html.contains("测试运行中"));
}

#[test]
fn is_test_outfile_detects_test_path() {
    assert!(is_test_outfile("test/test.html"));
    assert!(is_test_outfile("./test/test.html"));
    assert!(!is_test_outfile("index.html"));
    assert!(!is_test_outfile("js/main.js"));
    assert!(!is_test_outfile("testx/index.html"));
}

#[test]
fn build_html_escapes_title() {
    let html = build_html("x", "A & B", false);
    // title 直接插入，不转义（与 build_inline.py 行为一致）
    assert!(html.contains("<title>A & B</title>"));
}

#[test]
fn resolve_project_path_absolute_and_relative() {
    let wd = std::path::Path::new("/proj");
    assert_eq!(
        resolve_project_path(wd, "js/main.js"),
        std::path::PathBuf::from("/proj/js/main.js")
    );
    assert_eq!(
        resolve_project_path(wd, "/abs/main.js"),
        std::path::PathBuf::from("/abs/main.js")
    );
}

#[test]
fn truncate_short_and_long() {
    assert_eq!(truncate("short", 100), "short");
    let long = "x".repeat(200);
    let out = truncate(&long, 100);
    assert!(out.contains("truncated"));
    assert!(out.len() < 200);
}
