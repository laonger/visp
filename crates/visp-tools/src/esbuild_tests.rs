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
    let html = build_html("x();", r#"</title><script>alert(1)</script>"#, false);
    assert!(
        !html.contains("</title><script>"),
        "title 未转义导致 HTML 注入"
    );
    assert!(html.contains("&lt;script&gt;"), "应包含转义后的实体");
    assert!(html.contains("<title>"), "应保留 <title> 标签本身");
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

#[test]
fn truncate_respects_char_boundary() {
    // 多字节 UTF-8 内容按字节截断不得 panic，且结果以截断标记结尾
    let s = "构建失败：中文错误信息αβγ".repeat(1000);
    let out = truncate(&s, 10);
    assert!(out.ends_with("\n... [output truncated at 10 bytes]"));
}

#[test]
fn truncate_ascii_short() {
    // 基线：短字符串原样返回
    assert_eq!(truncate("short", 100), "short");
}

#[test]
fn dom_contract_detects_dangling_getelementbyid() {
    let bundle = "document.getElementById('gameCanvas');";
    let html = build_html(bundle, "Game", false);
    let dangling = check_dom_contract(&html, bundle);
    assert!(dangling.iter().any(|id| id == "gameCanvas"));
}

#[test]
fn dom_contract_no_warning_for_existing_id() {
    let bundle = "document.getElementById('game');";
    let html = build_html(bundle, "Game", false);
    assert!(check_dom_contract(&html, bundle).is_empty());
}

#[test]
fn dom_contract_dynamic_created_id_not_reported() {
    let bundle =
        "var el = document.createElement('div'); el.id = 'hud'; document.getElementById('hud');";
    let html = build_html(bundle, "Game", false);
    assert!(check_dom_contract(&html, bundle).is_empty());
}

#[test]
fn dom_contract_query_selector() {
    let html = build_html("document.querySelector('#game');", "Game", false);
    assert!(check_dom_contract(&html, "document.querySelector('#game');").is_empty());
    let html = build_html("document.querySelector('#missing');", "Game", false);
    assert!(
        check_dom_contract(&html, "document.querySelector('#missing');")
            .iter()
            .any(|id| id == "missing")
    );
}

#[test]
fn test_contract_full_runner_passes() {
    // 标准模板 runner（含上报协议 + window.run）→ 无警告
    let bundle = "window.__vispReportTestResults({passed:1,failed:0}); window.run = runTests;";
    assert!(check_test_contract(bundle).is_empty());
}

#[test]
fn test_contract_missing_report_warns() {
    // 自写 runner 漏上报协议（f46/f48 教训）→ 报上报协议警告
    let bundle =
        "export function runTests() { return {passed:1,failed:0}; } window.run = runTests;";
    let warns = check_test_contract(bundle);
    assert!(
        warns.iter().any(|w| w.contains("__vispReportTestResults")),
        "应警告缺少上报协议: {warns:?}"
    );
    assert!(
        !warns.iter().any(|w| w.contains("window.run")),
        "run 已暴露不应警告"
    );
}

#[test]
fn test_contract_missing_run_warns() {
    // 缺 window.run 暴露（f34/f46 教训）→ 报 run 暴露警告
    let bundle = "function run() { window.__vispReportTestResults({passed:0,failed:0}); }";
    let warns = check_test_contract(bundle);
    assert!(
        warns.iter().any(|w| w.contains("window.run")),
        "应警告缺 window.run: {warns:?}"
    );
    assert!(
        !warns.iter().any(|w| w.contains("__vispReportTestResults")),
        "上报协议已有不应警告"
    );
}

#[test]
fn test_contract_both_missing_warns_twice() {
    // 完全自写的 runner（无上报 + 无 run 暴露）→ 两条警告
    let bundle = "export function runTests() { return {passed:1,failed:0}; }";
    let warns = check_test_contract(bundle);
    assert_eq!(warns.len(), 2, "应报上报协议 + run 暴露两条警告: {warns:?}");
}

#[test]
fn test_boot_contract_exposed_passes() {
    // 暴露了 window.boot → 无警告
    let bundle = "function boot() { window.__gameReady(); } window.boot = boot;";
    assert!(check_boot_contract(bundle).is_empty());
}

#[test]
fn test_boot_contract_missing_warns() {
    // 未暴露 window.boot（f21/f49 教训）→ 警告含 boot
    let bundle = "function boot() { initGame(); }";
    let warns = check_boot_contract(bundle);
    assert_eq!(warns.len(), 1);
    assert!(
        warns[0].contains("window.boot"),
        "警告应提及 window.boot: {}",
        warns[0]
    );
    assert!(
        warns[0].contains("boot"),
        "警告应提及 boot 崩溃: {}",
        warns[0]
    );
}
