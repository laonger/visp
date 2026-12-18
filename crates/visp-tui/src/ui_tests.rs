use super::*;

// ── cache_width 同步（鼠标 hit-test 依赖） ───────────────────

#[test]
fn test_render_sets_cache_width_for_hit_test() {
    // 回归：cache_width 此前从未被赋值（恒为 0），导致 AgentCall 头部的
    // "[show in new tab]" 按钮命中矩形按宽度 0 计算，点击永远无效。
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::AgentCall {
            name: "explorer".into(),
        },
        r#"{"prompt":"test"}"#.into(),
    );
    app.tab_bar.tabs[0].messages[0].sub_session_id = Some("sub-1".into());

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    // 渲染后 cache_width 必须等于渲染宽度（area.width 76 - 1 - 2 = 73）
    assert_eq!(app.cache_width, 73);
    assert!(!app.message_caches.is_empty());

    // 用渲染产出的 cache_width 做按钮命中检测：header 行在 block 内
    // 第 3 行（top_margin=1 + margin_vertical=1），列取按钮区域中部
    let virtual_row = 2u32;
    let content_w = app.cache_width;
    let button_start = 1u16 + content_w - (2 + 18);
    let hit = crate::tool_ui::agent_open_tab_hit_test(
        app.messages(),
        &app.message_caches,
        virtual_row,
        button_start + 2,
        content_w,
    );
    assert_eq!(hit.as_deref(), Some("sub-1"));
}

#[test]
fn test_split_model_name_normal() {
    assert_eq!(
        split_model_name("Ollama/deepseek-v4-flash"),
        ("Ollama", "deepseek-v4-flash")
    );
}

#[test]
fn test_split_model_name_no_slash() {
    assert_eq!(
        split_model_name("deepseek-v4-flash"),
        ("", "deepseek-v4-flash")
    );
}

#[test]
fn test_split_model_name_with_parens_no_slash() {
    assert_eq!(
        split_model_name("DeepSeek v4 Flash(Ollama)"),
        ("", "DeepSeek v4 Flash(Ollama)")
    );
}

#[test]
fn test_split_model_name_multi_word() {
    assert_eq!(
        split_model_name("Anthropic/Claude Sonnet"),
        ("Anthropic", "Claude Sonnet")
    );
}

#[test]
fn test_format_status_left_generating() {
    let s = format_status_left("abc12345", "Ollama/DeepSeek", true);
    assert_eq!(s, "abc12345 | DeepSeek(Ollama) | Generating");
}

#[test]
fn test_format_status_left_idle() {
    let s = format_status_left("sess_xyz", "Anthropic/Claude Sonnet", false);
    assert_eq!(s, "sess_xyz | Claude Sonnet(Anthropic) | Idle");
}

#[test]
fn test_format_status_left_empty_provider() {
    let s = format_status_left("abcdefgh", "ollama/deepseek-v4-flash", false);
    assert_eq!(s, "abcdefgh | deepseek-v4-flash(ollama) | Idle");
}

#[test]
fn test_format_status_tokens() {
    let mut app = AppState::new("sess".into(), "m".into(), "m".into(), "/tmp/p".into());
    app.total_input_tokens = 1234;
    app.total_output_tokens = 567;
    app.total_cache_creation_input_tokens = 89;
    app.total_cache_read_input_tokens = 10000;
    assert_eq!(
        format_status_tokens(&app),
        "Tokens: 1.2k i / 0.6k o | Cache: 89 c / 10.0k r"
    );
}

#[test]
fn test_render_status_bar_two_rows() {
    // 冒烟测试：状态栏渲染为 2 行，第 1 行含 model/status + 快捷键，
    // 第 2 行含工作目录 + token 统计
    let mut app = AppState::new(
        "sess_12345678".into(),
        "m".into(),
        "Anthropic/Claude Sonnet".into(),
        "/tmp/project".into(),
    );
    app.total_input_tokens = 1234;
    app.total_output_tokens = 567;

    let backend = ratatui::backend::TestBackend::new(120, 30);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();

    // 第 1 行：model(provider) + status
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Claude Sonnet(Anthropic)") && l.contains("| Idle"))
    );
    // 第 1 行右侧：快捷键
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Ctrl-d: quit | /help = help"))
    );
    // 第 2 行：工作目录 + token 统计
    assert!(
        lines
            .iter()
            .any(|l| l.contains("/tmp/project") && l.contains("Tokens:"))
    );
}

// ── 状态栏：token 数值压缩（k/m/b） ──────────────────

#[test]
fn test_format_number_compression() {
    // 阈值以内原样显示（“超过 100”指严格大于）
    assert_eq!(format_number(0), "0");
    assert_eq!(format_number(89), "89");
    assert_eq!(format_number(100), "100");
    // 超过 100 → k（一位小数，形如 0.xk）
    assert_eq!(format_number(101), "0.1k");
    assert_eq!(format_number(567), "0.6k");
    assert_eq!(format_number(10_001), "10.0k");
    assert_eq!(format_number(56_789), "56.8k");
    // 超过十万 → m
    assert_eq!(format_number(100_001), "0.1m");
    assert_eq!(format_number(123_456), "0.1m");
    assert_eq!(format_number(12_345_678), "12.3m");
    // 超过亿 → b
    assert_eq!(format_number(100_000_001), "0.1b");
    assert_eq!(format_number(987_654_321_098), "987.7b");
}

#[test]
fn test_format_status_tokens_compression() {
    let mut app = AppState::new("sess".into(), "m".into(), "m".into(), "/tmp/p".into());
    app.total_input_tokens = 123_456;
    app.total_output_tokens = 12_345_678;
    app.total_cache_creation_input_tokens = 89;
    app.total_cache_read_input_tokens = 10_000_001;
    assert_eq!(
        format_status_tokens(&app),
        "Tokens: 0.1m i / 12.3m o | Cache: 89 c / 10.0m r"
    );
}

// ── 状态栏：workdir 动态压缩 ─────────────────────────

#[test]
fn test_compress_workdir_fits() {
    // 优先全长度
    assert_eq!(compress_workdir("/tmp/project", 20), "/tmp/project");
    assert_eq!(compress_workdir("/tmp/project", 12), "/tmp/project");
}

#[test]
fn test_compress_workdir_zero_width() {
    assert_eq!(compress_workdir("/tmp/project", 0), "");
}

#[test]
fn test_compress_workdir_middle() {
    // 阶段 1：压缩中间路径段，保留头尾、以 "..." 替代
    assert_eq!(
        compress_workdir("/Users/laonger/visp", 15),
        "/Users/.../visp"
    );
}

#[test]
fn test_compress_workdir_middle_keeps_max_segments() {
    let path = "/Users/laonger/Documents/Work/self/coding_agent/visp";
    let out = compress_workdir(path, 45);
    // 在宽度允许下尽量多保留头部与尾部路径段
    assert_eq!(out, "/Users/laonger/.../self/coding_agent/visp");
    assert!(out.chars().count() <= 45);
}

#[test]
fn test_compress_workdir_head() {
    // 阶段 2：中间压缩仍超长 → 压缩头部，形如 ".../xxx"
    assert_eq!(compress_workdir("/Users/laonger/visp", 12), ".../visp");
}

#[test]
fn test_compress_workdir_no_slash_fallback() {
    // 无 '/' 边界时退化为尾部截断
    assert_eq!(compress_workdir("abcdefghij", 6), "...hij");
}

#[test]
fn test_render_status_bar_compresses_long_workdir() {
    // 渲染级：窄终端下长 workdir 被压缩，且仍显示 Tokens 统计
    let mut app = AppState::new(
        "sess_12345678".into(),
        "m".into(),
        "Anthropic/Claude Sonnet".into(),
        "/Users/laonger/Documents/Work/self/coding_agent/visp".into(),
    );

    let backend = ratatui::backend::TestBackend::new(80, 30);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();

    let row = lines
        .iter()
        .find(|l| l.contains("Tokens:"))
        .expect("status bar row 2 should contain Tokens stats");
    assert!(row.contains("..."), "workdir should be compressed: {row}");
    assert!(
        row.trim_start().starts_with('/'),
        "compressed workdir should keep head segment: {row}"
    );
}

// ── tab_label_line 测试 ──────────────────────────────

#[test]
fn test_tab_label_running_shows_yellow_arrow() {
    let tab = TabEntry::new("sid".to_string(), "agentA");
    // 默认状态为 Running
    assert_eq!(tab.status, AgentStatus::Running);
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[1].content, "▶ ");
    assert_eq!(line.spans[1].style.fg, Some(Color::Yellow));
}

#[test]
fn test_tab_label_done_shows_green_check() {
    let mut tab = TabEntry::new("sid".to_string(), "agentB");
    tab.status = AgentStatus::Done;
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[1].content, "✓ ");
    assert_eq!(line.spans[1].style.fg, Some(Color::Green));
}

#[test]
fn test_tab_label_error_shows_red_cross() {
    let mut tab = TabEntry::new("sid".to_string(), "agentC");
    tab.status = AgentStatus::Error;
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[1].content, "✗ ");
    assert_eq!(line.spans[1].style.fg, Some(Color::Red));
}

#[test]
fn test_tab_label_contains_agent_name() {
    let tab = TabEntry::new("sid".to_string(), "my-agent");
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[2].content, "my-agent");
}

#[test]
fn test_default_tab_also_shows_status() {
    let tab = TabEntry::new("main-sid".to_string(), "default");
    assert_eq!(tab.status, AgentStatus::Running);
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[1].content, "▶ ");
    assert_eq!(line.spans[1].style.fg, Some(Color::Yellow));
    assert_eq!(line.spans[2].content, "default");
}

#[test]
fn test_tab_label_inactive_uses_space_padding() {
    let tab = TabEntry::new("sid".to_string(), "X");
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[0].content, " ");
    assert_eq!(line.spans[3].content, " ");
}

#[test]
fn test_tab_label_active_uses_brackets() {
    let tab = TabEntry::new("sid".to_string(), "X");
    let line = tab_label_line(&tab, true);
    assert_eq!(line.spans[0].content, "[");
    assert_eq!(line.spans[3].content, "]");
}

#[test]
fn test_tab_label_view_only_shows_gray_icon() {
    let mut tab = TabEntry::new("sid".to_string(), "agentV");
    tab.status = AgentStatus::ViewOnly;
    let line = tab_label_line(&tab, false);
    assert_eq!(line.spans[1].content, "◷ ");
    assert_eq!(line.spans[1].style.fg, Some(Color::DarkGray));
    assert_eq!(line.spans[2].content, "agentV");
}

#[test]
fn test_tab_label_render_width_unchanged_for_active() {
    // 方括号与空格同宽（1 col），label 渲染宽度对 active/inactive 一致
    let mut tab = TabEntry::new("sid".to_string(), "default");
    tab.is_main = true; // 主 tab 无 ✕
    assert_eq!(tab_label_render_width(&tab), 11);
}

// ── tab_label_render_width ───────────────────────────────────

#[test]
fn test_tab_label_render_width_ascii_name() {
    let mut tab = TabEntry::new("sid".to_string(), "default");
    tab.is_main = true; // 主 tab 无 ✕
    // 1 (左空格) + 2 (符号 "▶ ") + 7 ("default") + 1 (右空格) = 11
    assert_eq!(tab_label_render_width(&tab), 11);
}

#[test]
fn test_tab_label_render_width_short_name() {
    let mut tab = TabEntry::new("sid".to_string(), "X");
    tab.is_main = true; // 主 tab 无 ✕
    // 1 + 2 + 1 + 1 = 5
    assert_eq!(tab_label_render_width(&tab), 5);
}

// ── hit_test_tab_x ───────────────────────────────────────────

#[test]
fn test_hit_test_first_tab() {
    // 单 tab，label_w=5, ratatui pad_l=0, pad_r=1 → 占 [0..6)
    let widths = vec![5u16];
    assert_eq!(hit_test_tab_x(0, &widths), Some(0));
    assert_eq!(hit_test_tab_x(5, &widths), Some(0));
    assert_eq!(hit_test_tab_x(6, &widths), None); // 越界
}

#[test]
fn test_hit_test_two_tabs_with_divider() {
    // tab0 label_w=5, tab1 label_w=4
    // 布局: tab0_span=6 [0..6) + divider[6..7) + tab1_span=5 [7..12)
    let widths = vec![5u16, 4u16];
    assert_eq!(hit_test_tab_x(0, &widths), Some(0));
    assert_eq!(hit_test_tab_x(5, &widths), Some(0));
    assert_eq!(hit_test_tab_x(6, &widths), None); // divider
    assert_eq!(hit_test_tab_x(7, &widths), Some(1));
    assert_eq!(hit_test_tab_x(11, &widths), Some(1));
    assert_eq!(hit_test_tab_x(12, &widths), None);
}

#[test]
fn test_hit_test_empty_widths() {
    assert_eq!(hit_test_tab_x(0, &[]), None);
}

// ── tab_at_screen ────────────────────────────────────────────

#[test]
fn test_tab_at_screen_default_tab() {
    let mut tab_bar = crate::app::TabBar::new("main".into());
    tab_bar.last_tab_area_x = 2;
    tab_bar.last_tab_area_y = 1;
    tab_bar.last_term_width = 80;
    // default 名 = "default", label_w=11, +pad_r=1 → span=12. 屏幕范围 col [2..14)
    assert_eq!(tab_at_screen(&tab_bar, 2, 1), Some(0));
    assert_eq!(tab_at_screen(&tab_bar, 13, 1), Some(0));
    assert_eq!(tab_at_screen(&tab_bar, 14, 1), None);
}

#[test]
fn test_tab_at_screen_sub_tab() {
    let mut tab_bar = crate::app::TabBar::new("main".into());
    tab_bar.insert_sub_agent("sub-1", "X", false); // label_w = 1+2+1+1+1(✕) = 6
    tab_bar.last_tab_area_x = 2;
    tab_bar.last_tab_area_y = 1;
    tab_bar.last_term_width = 80;
    // 布局（rel_x 起算）：default span=12 [0..12) + divider[12..13) + sub span=7 [13..20)
    // 屏幕坐标 = 2 + rel_x
    assert_eq!(tab_at_screen(&tab_bar, 2, 1), Some(0)); // default 起点
    assert_eq!(tab_at_screen(&tab_bar, 13, 1), Some(0)); // default 末位
    assert_eq!(tab_at_screen(&tab_bar, 14, 1), None); // divider (rel_x=12)
    assert_eq!(tab_at_screen(&tab_bar, 15, 1), Some(1)); // sub 起点 (rel_x=13)
    assert_eq!(tab_at_screen(&tab_bar, 21, 1), Some(1)); // sub 末位 (rel_x=19)
    assert_eq!(tab_at_screen(&tab_bar, 22, 1), None); // 超出
}

#[test]
fn test_tab_at_screen_wrong_row_returns_none() {
    let mut tab_bar = crate::app::TabBar::new("main".into());
    tab_bar.last_tab_area_x = 2;
    tab_bar.last_tab_area_y = 1;
    tab_bar.last_term_width = 80;
    // 点击在分隔线行（y+1）或其他行 → None
    assert_eq!(tab_at_screen(&tab_bar, 5, 0), None);
    assert_eq!(tab_at_screen(&tab_bar, 5, 2), None);
}

#[test]
fn test_tab_at_screen_left_of_area_returns_none() {
    let mut tab_bar = crate::app::TabBar::new("main".into());
    tab_bar.last_tab_area_x = 5;
    tab_bar.last_tab_area_y = 1;
    tab_bar.last_term_width = 80;
    assert_eq!(tab_at_screen(&tab_bar, 4, 1), None);
}

// ── 关闭按钮 ✕ 测试 ──────────────────────────────────────────

#[test]
fn test_tab_label_done_has_close_button() {
    let mut tab = TabEntry::new("sid".to_string(), "agent");
    tab.status = AgentStatus::Done;
    let line = tab_label_line(&tab, false);
    // 最后一个 span 是 ✕
    let last = line.spans.last().unwrap();
    assert_eq!(last.content, "✕");
}

#[test]
fn test_tab_label_running_has_close_button() {
    let tab = TabEntry::new("sid".to_string(), "agent");
    // 默认 Running，子 tab 也显示 ✕
    let line = tab_label_line(&tab, false);
    let last = line.spans.last().unwrap();
    assert_eq!(last.content, "✕");
}

#[test]
fn test_tab_label_main_no_close_button() {
    let mut tab = TabEntry::new("main".to_string(), "default");
    tab.is_main = true;
    tab.status = AgentStatus::Done;
    let line = tab_label_line(&tab, false);
    let last = line.spans.last().unwrap();
    assert_ne!(last.content, "✕");
}

#[test]
fn test_tab_label_render_width_includes_close_button() {
    let mut tab = TabEntry::new("sid".to_string(), "agent");
    tab.status = AgentStatus::Done;
    // 1(lpad) + 2(symbol) + 5("agent") + 1(rpad) + 1(✕) = 10
    assert_eq!(tab_label_render_width(&tab), 10);
}

#[test]
fn test_tab_label_render_width_running_has_close() {
    let tab = TabEntry::new("sid".to_string(), "agent");
    // Running: 1+2+5+1+1(✕) = 10
    assert_eq!(tab_label_render_width(&tab), 10);
}

#[test]
fn test_close_tab_by_index() {
    let mut tb = crate::app::TabBar::new("main".into());
    tb.insert_sub_agent("sub1".to_string(), "agentA".to_string(), false);
    tb.insert_sub_agent("sub2".to_string(), "agentB".to_string(), false);
    // insert_sub_agent inserts at index 1, so order is [main, sub2, sub1]
    assert_eq!(tb.tabs[1].agent_name, "agentB");
    assert_eq!(tb.tabs[2].agent_name, "agentA");

    // Running tabs can now be closed (agent continues in background)
    assert!(tb.close_tab(1));
    assert_eq!(tb.tabs.len(), 2);
    assert_eq!(tb.tabs[1].agent_name, "agentA");
}

#[test]
fn test_close_tab_main_returns_false() {
    let mut tb = crate::app::TabBar::new("main".into());
    assert!(!tb.close_tab(0));
}

#[test]
fn test_close_tab_stores_in_closed_tabs() {
    let mut tb = crate::app::TabBar::new("main".into());
    tb.insert_sub_agent("sub1".to_string(), "agentA".to_string(), false);
    assert!(tb.close_tab(1));
    assert_eq!(tb.tabs.len(), 1);
    assert_eq!(tb.closed_tabs.len(), 1);
    assert_eq!(tb.closed_tabs[0].session_id, "sub1");
}

#[test]
fn test_find_or_restore_tab_from_closed() {
    let mut tb = crate::app::TabBar::new("main".into());
    tb.insert_sub_agent("sub1".to_string(), "agentA".to_string(), false);
    // Close the tab -> moved to closed_tabs
    assert!(tb.close_tab(1));
    assert_eq!(tb.tabs.len(), 1);
    // Restore it
    let idx = tb.find_or_restore_tab("sub1").unwrap();
    assert_eq!(idx, 1);
    assert_eq!(tb.tabs.len(), 2);
    assert_eq!(tb.tabs[1].session_id, "sub1");
    assert_eq!(tb.closed_tabs.len(), 0);
}

#[test]
fn test_find_or_restore_tab_already_active() {
    let mut tb = crate::app::TabBar::new("main".into());
    tb.insert_sub_agent("sub1".to_string(), "agentA".to_string(), false);
    // Tab is active -> find_or_restore returns existing index
    let idx = tb.find_or_restore_tab("sub1").unwrap();
    assert_eq!(idx, 1);
    assert_eq!(tb.tabs.len(), 2); // no new tab created
}

#[test]
fn test_find_or_restore_tab_not_found() {
    let mut tb = crate::app::TabBar::new("main".into());
    assert!(tb.find_or_restore_tab("nonexistent").is_none());
}

// ── 正在推理时的输入栏：Generating 状态框 ──────────

#[test]
fn test_render_generating_box_shows_tokens_per_second() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.set_generating(true);
    // 流式文本 + 计时器：400 chars / 4 ≈ 100 tokens / 2s → ~50.0 tokens/s
    app.append_streaming(&"a".repeat(400));
    app.active_tab_mut().stream_started_at =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(2));

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();

    assert!(
        lines
            .iter()
            .any(|l| l.contains("Generating") && l.contains("tokens/s output")),
        "应有 Generating 状态框：{:?}",
        lines
            .iter()
            .filter(|l| l.contains("Generating"))
            .collect::<Vec<_>>()
    );
    // 解析速率数值：elapsed 略大于 2s，速率应在 (48, 50] 区间
    let line = lines
        .iter()
        .find(|l| l.contains("tokens/s output"))
        .expect("应有速率行");
    let tps: f64 = line
        .split_whitespace()
        .find_map(|t| t.parse::<f64>().ok())
        .expect("速率行应含数值");
    assert!(
        (48.0..=50.0).contains(&tps),
        "速率 {tps} 应接近 100 tokens / 2s = 50"
    );
}

#[test]
fn test_render_generating_box_rate_pending_shows_placeholder() {
    // 流刚开始（< 0.5s）：速率显示 "--"
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.set_generating(true);
    app.append_streaming(&"a".repeat(100));
    app.active_tab_mut().stream_started_at = Some(std::time::Instant::now());

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("-- tokens/s output")),
        "速率未就绪应显示 --：{:?}",
        lines
            .iter()
            .filter(|l| l.contains("Generating"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_generating_input_area_same_height_as_idle() {
    // 回归：推理时输入框曾塌缩为 1 行状态条。要求推理状态与输入状态
    // 保持同一几何高度——占位内容行应渲染在同一屏幕行上
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());

    let render_rows = |app: &mut AppState| -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::render(app, f)).unwrap();
        let buffer = terminal.backend().buffer();
        buffer
            .content()
            .chunks(buffer.area().width as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect()
    };

    let idle_y = render_rows(&mut app)
        .iter()
        .position(|l| l.contains("Type your message..."))
        .expect("idle 应有输入占位");

    app.set_generating(true);
    let gen_rows = render_rows(&mut app);
    let gen_y = gen_rows
        .iter()
        .position(|l| l.contains("Generating"))
        .expect("推理中应有 Generating 状态占位");
    assert_eq!(
        idle_y, gen_y,
        "推理时输入框内容行位置应与输入状态一致（同一高度）"
    );
}

// ── 对话栏：assistant 消息（无边框）+ 统计页脚 ──────────

#[test]
fn test_render_assistant_block_plain_and_footer() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(LineType::Assistant, "Hello world".into());
    let footer_text = "[12:00:00 | Tokens 1234 in / 567 out on 50.0 t/s | Tools: 3]";
    app.active_tab_mut().messages[0]
        .content
        .push_str(&format!("\n\n{footer_text}"));
    app.active_tab_mut().messages[0].version += 1;

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();

    // 无边框设计：正文行不再有 │ / ┌ / └ 包裹
    let body = lines
        .iter()
        .find(|l| l.contains("Hello world"))
        .expect("应有正文行");
    assert!(
        !body.contains('│') && !body.contains('┌') && !body.contains('└'),
        "正文行不应有边框：{body:?}"
    );
    // 统计页脚仍显示，且无边框
    let footer_line = lines
        .iter()
        .find(|l| l.contains(footer_text))
        .expect("应有统计页脚");
    assert!(
        !footer_line.contains('│') && !footer_line.contains('┌') && !footer_line.contains('└'),
        "统计行不应有边框：{footer_line:?}"
    );
}

#[test]
fn test_render_assistant_block_without_footer_plain() {
    // 无统计行（usage 未消费）时同样无边框，只是没有页脚
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(LineType::Assistant, "Just text".into());

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect();
    let body = lines
        .iter()
        .find(|l| l.contains("Just text"))
        .expect("应有正文行");
    assert!(
        !body.contains('│') && !body.contains('┌') && !body.contains('└'),
        "正文行不应有边框：{body:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("| Tokens")),
        "无 usage 时不应有统计行"
    );
}

// ── assistant 渲染模式切换按钮（code mode / rendered mode）────

#[test]
fn test_assistant_mode_button_hit_test_and_toggle() {
    // 回归：按钮与页脚时间戳行同排、右对齐，命中区间应随 raw_mode
    // 切换后的按钮文本变化。
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::Assistant,
        "**bold**\n\n[1:00 | Tokens: 10 | Tools: 0]".into(),
    );
    let _ = render_lines(&mut app, 80, 24);

    let msg_id = app.messages()[0].id;
    let content_w = app.cache_width;
    let style = crate::theme::ASSISTANT_STYLE;
    let cache = &app.message_caches[0];
    assert!(!cache.raw_mode);
    // 命中行为 block 最后一条内容行（页脚行）
    let button_row = (style.top_margin + style.margin_vertical) as u32 + cache.line_count - 1;
    let (start, end) = crate::tool_ui::assistant_mode_button_span(content_w, false);

    let hit = |row: u32, col: u16| {
        crate::tool_ui::assistant_mode_button_hit_test(
            app.messages(),
            &app.message_caches,
            row,
            col,
            content_w,
        )
    };
    assert_eq!(hit(button_row, start + 2), Some(msg_id), "按钮区间内应命中");
    assert_eq!(hit(button_row, start - 1), None, "按钮左侧不应命中");
    assert_eq!(hit(button_row, end), None, "区间右端开区间不应命中");
    assert_eq!(hit(button_row - 1, start + 2), None, "正文行不应命中");
    assert_eq!(hit(button_row + 1, start + 2), None, "页脚行下一行不应命中");

    // 切到 raw 模式：按钮文本变长，命中区间随 cache.raw_mode 更新
    app.toggle_raw_mode(msg_id);
    let _ = render_lines(&mut app, 80, 24);
    let cache = &app.message_caches[0];
    assert!(cache.raw_mode);
    let button_row = (style.top_margin + style.margin_vertical) as u32 + cache.line_count - 1;
    let (start_raw, _) = crate::tool_ui::assistant_mode_button_span(content_w, true);
    assert_eq!(
        crate::tool_ui::assistant_mode_button_hit_test(
            app.messages(),
            &app.message_caches,
            button_row,
            start_raw + 2,
            content_w,
        ),
        Some(msg_id),
        "raw 模式下 [rendered mode] 按钮应可命中"
    );
}

#[test]
fn test_assistant_mode_button_absent_without_footer() {
    // 无页脚时间戳行的 assistant 消息不显示按钮，也不应命中
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(LineType::Assistant, "**bold**".into());
    let lines = render_lines(&mut app, 80, 24);
    assert!(
        !lines.iter().any(|l| l.contains("[code mode]")),
        "无页脚时不应显示 [code mode]"
    );

    let content_w = app.cache_width;
    let style = crate::theme::ASSISTANT_STYLE;
    let cache = &app.message_caches[0];
    let last_row =
        (style.top_margin + style.margin_vertical) as u32 + cache.line_count.saturating_sub(1);
    let (start, _) = crate::tool_ui::assistant_mode_button_span(content_w, false);
    assert_eq!(
        crate::tool_ui::assistant_mode_button_hit_test(
            app.messages(),
            &app.message_caches,
            last_row,
            start + 2,
            content_w,
        ),
        None,
        "无页脚时点击最后内容行不应命中按钮"
    );
}

#[test]
fn test_assistant_raw_mode_renders_plain_text() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::Assistant,
        "**bold** and `code`\n\n[1:00 | Tokens: 10 | Tools: 0]".into(),
    );

    let normal = render_lines(&mut app, 80, 24);
    let content_w = app.cache_width;
    let (start, _) = crate::tool_ui::assistant_mode_button_span(content_w, false);
    let footer_line = normal
        .iter()
        .find(|l| l.contains("| Tokens"))
        .expect("正常模式应有页脚行");
    assert!(
        footer_line.contains("[code mode]"),
        "正常模式页脚行应含 [code mode] 按钮：{footer_line:?}"
    );
    // 右对齐：按钮起点与 hit-test span 一致（行被 pad 到 cache width）
    let x_off = app.chat_area_rect.0 as usize;
    let chars: Vec<char> = footer_line.chars().collect();
    let btn: String = chars[x_off + start as usize..x_off + start as usize + "[code mode]".len()]
        .iter()
        .collect();
    assert_eq!(btn, "[code mode]", "按钮应右对齐在 span 起点");
    assert!(
        !normal.iter().any(|l| l.contains("**bold**")),
        "正常模式应将 markdown 渲染为文本"
    );

    let msg_id = app.messages()[0].id;
    app.toggle_raw_mode(msg_id);
    let raw = render_lines(&mut app, 80, 24);
    let (start_raw, _) = crate::tool_ui::assistant_mode_button_span(content_w, true);
    let footer_line = raw
        .iter()
        .find(|l| l.contains("| Tokens"))
        .expect("raw 模式应有页脚行");
    assert!(
        footer_line.contains("[rendered mode]"),
        "raw 模式页脚行应含 [rendered mode] 按钮：{footer_line:?}"
    );
    let chars: Vec<char> = footer_line.chars().collect();
    let btn: String = chars
        [x_off + start_raw as usize..x_off + start_raw as usize + "[rendered mode]".len()]
        .iter()
        .collect();
    assert_eq!(btn, "[rendered mode]", "raw 模式按钮应右对齐在 span 起点");
    assert!(
        raw.iter().any(|l| l.contains("**bold** and `code`")),
        "raw 模式应显示原始 markdown 文本"
    );
    assert!(
        !raw.iter().any(|l| l.contains("[code mode]")),
        "raw 模式不应再显示 [code mode]"
    );
}

// ── 命令清单硬编码同步（计划 5a）────────────────────────────

fn render_lines(app: &mut AppState, width: u16, height: u16) -> Vec<String> {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(app, f)).unwrap();
    let buffer = terminal.backend().buffer();
    buffer
        .content()
        .chunks(buffer.area().width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect()
}

/// 5a-4：输入提示列表与帮助弹窗均含 /reload，且帮助文案含 daemon.toml 说明。
#[test]
fn test_reload_listed_in_hint_and_help_with_daemon_note() {
    // 输入框键入 "/" → 命令提示行列出 /reload
    // （提示为单行拼接，宽度需足够容纳全部命令，故用 120 列渲染）
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.textarea.insert_str("/");
    let hint_lines = render_lines(&mut app, 120, 24);
    assert!(
        hint_lines.iter().any(|l| l.contains("/reload")),
        "输入提示列表应含 /reload：{:?}",
        hint_lines
            .iter()
            .filter(|l| l.contains('/'))
            .collect::<Vec<_>>()
    );

    // 帮助弹窗：命令表含 /reload，且注明 daemon.toml 需重启
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.show_help = true;
    let help_lines = render_lines(&mut app, 100, 40);
    assert!(
        help_lines.iter().any(|l| l.contains("/reload")),
        "帮助弹窗命令表应含 /reload"
    );
    assert!(
        help_lines.iter().any(|l| l.contains("daemon.toml")),
        "帮助弹窗应注明 daemon.toml 变更需重启 daemon：{:?}",
        help_lines
            .iter()
            .filter(|l| l.contains("daemon"))
            .collect::<Vec<_>>()
    );
}

/// 7a-3：输入提示与帮助弹窗的命令清单均含 /compact。
#[test]
fn help_lists_compact() {
    // 输入框键入 "/" → 命令提示行列出 /compact
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.textarea.insert_str("/");
    let hint_lines = render_lines(&mut app, 120, 24);
    assert!(
        hint_lines.iter().any(|l| l.contains("/compact")),
        "输入提示列表应含 /compact：{:?}",
        hint_lines
            .iter()
            .filter(|l| l.contains('/'))
            .collect::<Vec<_>>()
    );

    // 帮助弹窗：命令表含 /compact
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.show_help = true;
    let help_lines = render_lines(&mut app, 100, 40);
    assert!(
        help_lines.iter().any(|l| l.contains("/compact")),
        "帮助弹窗命令表应含 /compact"
    );
}

// ── 拖拽选择高亮：只涂蓝 block 内的内容 ───────────────────────

#[test]
fn test_selection_highlight_only_block_content() {
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::ToolCall {
            name: "bash".into(),
        },
        r#"{"command":"ls"}"#.into(),
    );

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    // 渲染后行归属表必须已填充
    assert!(!app.block_rows.content.is_empty(), "content rows 未记录");
    assert!(!app.block_rows.blank.is_empty(), "blank rows 未记录");

    // TOOL_CALL_STYLE: top_margin=1, margin_vertical=1, margin_horizontal=1
    // 内容列范围 = chat_area.x + 1 .. chat_area.x + content_w - 1
    let (cx, cy, cw, _) = app.chat_area_rect;
    let content_w = cw - 1;
    let expected_span = (cx + 1, cx + content_w - 1);

    // 取一个内容行验证 span 与渲染列一致
    let (&crow, &span) = app
        .block_rows
        .content
        .iter()
        .find(|&(_, &s)| s == expected_span)
        .expect("应存在与预期列范围一致的内容行");
    assert!(crow >= cy, "内容行应位于 chat area 内");

    // 全屏拖拽选择
    let sel = crate::selection::TextSelection {
        start: Some((0, 0)),
        end: Some((79, 23)),
    };
    terminal
        .draw(|f| super::apply_selection_highlight(f, &sel, 0, &app.block_rows))
        .unwrap();
    let buf = terminal.backend().buffer();

    // 内容行：内容列范围内涂蓝，边距列（x=0）不涂
    assert_eq!(buf[(span.0, crow)].bg, theme::SELECTION_BG);
    assert_eq!(buf[(cx, crow)].bg, Color::Reset);
    // 右侧阴影列（content_w）不涂
    assert_eq!(buf[(cx + content_w, crow)].bg, Color::Reset);

    // 留白行（top_margin 行 = 内容行上方 1 行）整行不涂
    let blank_row = crow - 1;
    assert!(app.block_rows.blank.contains(&blank_row));
    assert_eq!(buf[(cx + 5, blank_row)].bg, Color::Reset);

    // block 外的空气行（chat area 顶部第一行）保持全宽高亮
    let air_row = cy;
    assert!(!app.block_rows.content.contains_key(&air_row));
    assert!(!app.block_rows.blank.contains(&air_row));
    assert_eq!(buf[(cx, air_row)].bg, theme::SELECTION_BG);
    assert_eq!(buf[(cx + content_w - 1, air_row)].bg, theme::SELECTION_BG);
}

#[test]
fn test_block_rows_rebuilt_each_render() {
    // 每次渲染前必须清空行归属表，避免残留上一帧的行号
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::ToolCall {
            name: "bash".into(),
        },
        r#"{"command":"ls"}"#.into(),
    );

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();
    assert!(!app.block_rows.content.is_empty());
    let first = app.block_rows.content.clone();

    // 再次渲染（无状态变化）后表应被重建且内容一致
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();
    assert_eq!(app.block_rows.content, first);
}

// ── 回归：tool block 可点击区域 / 拖拽复制裁剪 ─────────────────

#[test]
fn test_tool_call_clickable_only_first_two_rows() {
    // 回归：展开态下点击完整 args / results 区域不应触发折叠，
    // 可点击区域仅限 block 内容区前两行（2026-07-27-ui.md）。
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::ToolCall {
            name: "bash".into(),
        },
        r#"{"command":"echo hello"}"#.into(),
    );
    app.tab_bar.tabs[0].messages[0].call_id = Some("call-1".into());
    app.insert_tool_result("call-1", "out\nline2\nline3".to_string());
    app.expanded_tool_calls.insert("call-1".into());

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    let content_w = app.cache_width;
    let hit = |row: u32| {
        crate::tool_ui::tool_block_hit_test(app.messages(), &app.message_caches, row, content_w)
    };

    // header 行（top_margin=1 + margin_vertical=1 → virtual_row=2）可点击
    assert_eq!(hit(2).as_deref(), Some("call-1"));
    // header 之后的所有内容行（args / results）均不可点击
    let block_h = crate::theme::style_for(app.messages()[0].line_type.clone())
        .total_height(app.message_caches[0].line_count);
    for row in 3..(2 + block_h) {
        assert_eq!(hit(row), None, "row {row} 不应触发折叠");
    }
}

#[test]
fn test_extract_selected_text_skips_scrollbar_and_blank_rows() {
    // 回归：拖拽复制会带上滚动条轨道字符 '│'（chat area 最右列）和
    // block 留白行的 padding。提取时按 block_rows 裁剪到内容列。
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    for i in 0..20 {
        app.add_message(
            LineType::ToolCall {
                name: "bash".into(),
            },
            format!(r#"{{"command":"echo cmd{i}"}}"#),
        );
    }

    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();

    // 20 条消息超出 24 行视窗 → 滚动条必须已渲染
    assert!(app.scrollbar_geo.is_some(), "滚动条未渲染");

    let (cx, cy, cw, ch) = app.chat_area_rect;
    // 选择坐标为内容坐标（屏幕行 + scroll_y）
    let sy = app.scroll_state.y;
    let sel = crate::selection::TextSelection {
        start: Some((cx, (cy as u32).saturating_add(sy))),
        end: Some((
            cx + cw - 1,
            (cy as u32 + ch as u32 - 1).saturating_add(sy),
        )),
    };
    let text = crate::selection::extract_selected_text(
        terminal.backend().buffer(),
        &sel,
        app.scroll_state.y,
        &app.block_rows,
        ratatui::layout::Rect::new(
            app.chat_area_rect.0,
            app.chat_area_rect.1,
            app.chat_area_rect.2,
            app.chat_area_rect.3,
        ),
    );

    assert!(!text.contains('│'), "复制文本不应包含滚动条轨道: {text:?}");
    assert!(
        text.contains("echo cmd"),
        "复制文本应包含 block 内容: {text:?}"
    );
    // block 留白行被跳过；block 之间的空气行产出空行（保留，与旧行为一致）
    for (i, line) in text.split('\n').enumerate() {
        assert!(
            !line.ends_with('│'),
            "第 {i} 行不应以滚动条轨道结尾: {line:?}"
        );
        assert_eq!(line.trim_end(), line, "第 {i} 行不应有行尾空白: {line:?}");
    }
}

// ── 远程图片缓存 key 一致性（鼠标点击全部失效回归） ─────────────

#[test]
fn test_ensure_all_caches_remote_only_image_stable() {
    // 回归：纯远程图片（path 为空、只有 remote_url）曾导致缓存每帧重建，
    // 使点击处理入口的新鲜度保护吞掉所有鼠标点击（tool block 折叠、
    // code mode 按钮、复制全部失效）。两个叠加根因：
    // 1) 未加载（None）被误标为 Some(Error)；
    // 2) 状态比较用 path="" 查询（得 None），而缓存构建用 remote_url 作 key。
    let mut app = AppState::new("sid".into(), "m".into(), "".into(), String::new());
    app.tab_bar.tabs[0].push_chat_line(
        LineType::Image {
            path: String::new(),
            alt_text: String::new(),
            remote_url: Some("https://example.com/a.png".into()),
        },
        String::new(),
        None,
    );
    app.chat_area_rect = (0, 0, 80, 24);

    // 首次调用构建缓存
    assert!(crate::ui::ensure_all_caches(&mut app, 78));
    // 未加载的图片不得被标记为 Error（Bug 1）
    assert_eq!(app.message_caches[0].image_state, None);
    // 后续调用必须稳定：不再重建（修复前恒为 true）
    assert!(!crate::ui::ensure_all_caches(&mut app, 78));
    assert!(!crate::ui::ensure_all_caches(&mut app, 78));
}

// ── 跨 tab 缓存污染（sub-agent tab 显示主 tab 内容的回归） ─────

#[test]
fn test_sub_tab_render_does_not_reuse_main_tab_cache() {
    // bug: 全局 message_caches 只按 msg_id 命中，而每个 tab 的消息 id
    // 都从 0 开始自增。主 tab 渲染出 AgentCall 块后切到 sub-agent tab，
    // 同 id 的消息误命中主 tab 的缓存，导致 sub tab 显示与主 tab 一模
    // 一样的 AgentCall 块。修复：MessageCache 记录所属 tab 的 session_id，
    // 缓存命中与保留均校验归属。
    let mut app = AppState::new("main".into(), "m".into(), "".into(), String::new());
    app.add_message(
        LineType::AgentCall {
            name: "explorer".into(),
        },
        r#"{"prompt":"MAIN TAB PROMPT"}"#.into(),
    );
    app.tab_bar.tabs[0].messages[0].sub_session_id = Some("sub-1".into());

    // 主 tab 渲染一次，建立缓存
    let backend = ratatui::backend::TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();
    assert!(
        app.message_caches.iter().all(|c| c.tab_id == "main"),
        "主 tab 渲染后缓存应归属 main"
    );

    // 插入并切到 sub-agent tab，给它一条自己的消息
    app.tab_bar.insert_sub_agent("sub-1", "explorer", false);
    app.tab_bar.activate(1);
    app.add_message_to_session("sub-1", LineType::User, "SUB TAB ONLY MESSAGE".into());

    terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content().iter().map(|c| c.symbol()).collect();

    // sub tab 不应渲染主 tab 的 AgentCall 块
    assert!(
        !text.contains("[show in new tab]"),
        "sub tab 泄漏了主 tab 的 AgentCall 块"
    );
    assert!(
        !text.contains("MAIN TAB PROMPT"),
        "sub tab 泄漏了主 tab 的 AgentCall 内容"
    );
    assert!(text.contains("SUB TAB ONLY MESSAGE"));
    // 渲染后缓存应全部归属 sub tab
    assert!(app.message_caches.iter().all(|c| c.tab_id == "sub-1"));
}

// ── 逻辑高度超过 u16::MAX 的溢出回归 ─────────────────────────

#[test]
fn test_total_height_beyond_u16_max_does_not_wrap() {
    let style = crate::theme::USER_STYLE;
    let h = style.total_height(70_000);
    assert!(h > u16::MAX as u32, "total_height 不应回绕到 u16: {h}");
    assert_eq!(
        h,
        70_000
            + style.top_margin as u32
            + style.margin_vertical as u32
            + style.bottom_pad as u32
    );
}

#[test]
fn test_viewport_intersect_beyond_u16_max() {
    // 内容坐标偏移 70_000 超过 u16::MAX：应正确返回相对可见行
    assert_eq!(viewport_intersect(70_000, 10, 69_995, 24, 100), Some((5, 10)));
    assert_eq!(viewport_intersect(70_000, 10, 70_000, 24, 100), Some((0, 10)));
    // 与视窗边界恰相邻：完全在视窗上方/下方均不可见
    assert_eq!(viewport_intersect(69_980, 10, 69_995, 24, 100), None);
    assert_eq!(viewport_intersect(70_020, 10, 69_995, 24, 100), None);
    // 极端 scroll 不得因 scroll + visible 溢出而回绕
    assert_eq!(
        viewport_intersect(u32::MAX, 10, u32::MAX, 24, 100),
        None
    );
}
