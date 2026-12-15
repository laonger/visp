mod app;
mod client;
mod command;
mod connection;
mod event;
mod image;
mod notify;
mod selection;
mod theme;
mod tool_ui;
mod ui;

use clap::Parser;
use client::VispClient;
use crossterm::tty::IsTty;
use visp_proto::visp::LlmConfig as ProtoLlmConfig;

#[derive(Parser)]
#[command(name = "visp", about = "visp CLI — AI coding assistant")]
struct Cli {
    /// daemon 地址。省略时取 daemon.toml 的 `[daemon].listen_addr`
    /// （受 `VISP_CONFIG_DIR` 影响），配置也读不到时才回退 `[::1]:50051`。
    #[arg(short = 'a', long)]
    addr: Option<String>,

    #[arg(short = 'p', long, default_value = ".")]
    project: String,

    #[arg(long)]
    model: Option<String>,

    #[arg(long)]
    temperature: Option<f64>,

    #[arg(long)]
    thinking_budget: Option<u32>,

    #[arg(short = 's', long)]
    session: Option<String>,

    #[arg(long)]
    list: bool,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    // ── 加载配置（通知等可选功能；失败不阻断启动）──────────────────
    let config = match visp_config::load_config(None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Warning: failed to load config, using defaults: {e}");
            visp_config::DaemonConfig::default()
        }
    };
    let addr = resolve_addr(cli.addr.clone(), &config);
    let notification = config.notification;
    // 协议 override 目前只影响 selected_protocol() 的可观测值；BEL 编码与协议无关。
    let protocol_override = match notification.protocol {
        visp_config::NotificationProtocol::Auto => None,
        visp_config::NotificationProtocol::Osc9 => Some(notify::Protocol::Osc9),
        visp_config::NotificationProtocol::Osc777 => Some(notify::Protocol::Osc777),
        visp_config::NotificationProtocol::Kitty99 => Some(notify::Protocol::Kitty99),
    };
    let notify_engine = notify::NotifyEngine::new(
        std::io::stdout().is_tty(),
        protocol_override,
        notification.enabled,
        notification.on_complete,
        notification.on_user_input,
        std::time::Duration::from_secs(notification.min_interval_secs),
    );
    tracing::debug!(
        "notification engine: protocol={:?}",
        notify_engine.selected_protocol()
    );

    let mut client = match VispClient::connect(&addr).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to connect to daemon at {}: {}", addr, e);
            eprintln!("Start daemon with: visp-daemon");
            eprintln!(
                "提示：daemon 与 TUI 必须指向同一地址；自定义配置目录时两边都要设 VISP_CONFIG_DIR。"
            );
            std::process::exit(1);
        }
    };

    match client.health_check().await {
        Ok(true) => {}
        _ => {
            eprintln!("Daemon is not healthy at {}", addr);
            std::process::exit(1);
        }
    }

    // ── --list mode ──────────────────────────────────────────
    if cli.list {
        match client.list_sessions().await {
            Ok(sessions) => {
                if sessions.is_empty() {
                    println!("No sessions found.");
                } else {
                    // Filter by project if -p provided
                    let project_path = std::path::PathBuf::from(&cli.project);
                    let project_str = project_path.to_string_lossy().to_string();
                    let filtered: Vec<_> = sessions
                        .iter()
                        .filter(|s| s.project_path == project_str)
                        .collect();

                    if filtered.is_empty() {
                        println!("No sessions found for project: {}", project_str);
                    } else {
                        println!("Sessions (project: {}):", project_str);
                        for s in &filtered {
                            let short_id: String = s.session_id.chars().take(8).collect();
                            let status = format!("{:?}", s.status);
                            println!("  {}  {}  {}", short_id, status, s.session_id);
                        }
                        println!("\nUse: visp -s <short-id> to resume a session");
                    }
                }
            }
            Err(e) => {
                eprintln!("Failed to list sessions: {}", e);
            }
        }
        return;
    }

    // ── Resolve session (new or existing) ───────────────────
    let session = if let Some(session_id) = &cli.session {
        // Resume existing session
        match client.get_session(session_id).await {
            Ok(s) => {
                // Validate -p matches session's project_path
                let project_path = std::path::PathBuf::from(&cli.project);
                let resolved_path = project_path.canonicalize().unwrap_or(project_path);
                let project_str = resolved_path.to_string_lossy().to_string();
                if s.project_path != project_str {
                    eprintln!(
                        "Error: Session '{}' belongs to project '{}', but -p is '{}'.",
                        s.session_id.chars().take(8).collect::<String>(),
                        s.project_path,
                        project_str
                    );
                    eprintln!("Use the correct project path: visp -p <project> -s <session-id>");
                    std::process::exit(1);
                }
                s
            }
            Err(e) => {
                eprintln!("Session '{}' not found: {}", session_id, e);
                // List recent sessions for guidance
                match client.list_sessions().await {
                    Ok(sessions) if !sessions.is_empty() => {
                        let project_path = std::path::PathBuf::from(&cli.project);
                        let resolved_path = project_path.canonicalize().unwrap_or(project_path);
                        let project_str = resolved_path.to_string_lossy().to_string();
                        let filtered: Vec<_> = sessions
                            .iter()
                            .filter(|s| s.project_path == project_str)
                            .collect();
                        if !filtered.is_empty() {
                            eprintln!("\nRecent sessions for '{}':", project_str);
                            for s in &filtered {
                                let short_id: String = s.session_id.chars().take(8).collect();
                                let status = format!("{:?}", s.status);
                                eprintln!("  {}  {}", short_id, status);
                            }
                            eprintln!("\nUse: visp -s <short-id> to resume");
                        }
                    }
                    _ => {}
                }
                std::process::exit(1);
            }
        }
    } else {
        // Create new session (existing logic)
        let mut extra = std::collections::HashMap::new();
        if let Some(budget) = cli.thinking_budget {
            extra.insert("thinking_budget_tokens".into(), budget.to_string());
        }
        let config = if cli.model.is_some() || cli.temperature.is_some() || !extra.is_empty() {
            Some(ProtoLlmConfig {
                model: cli.model.clone(),
                model_key: None,
                temperature: cli.temperature,
                max_output_tokens: None,
                max_context_tokens: None,
                extra,
            })
        } else {
            None
        };

        let project = std::path::PathBuf::from(&cli.project);
        let project_path = project.canonicalize().unwrap_or(project);
        let project_str = project_path.to_string_lossy().to_string();

        match client.create_session(&project_str, config).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Failed to create session: {}", e);
                std::process::exit(1);
            }
        }
    };

    // ── Start chat (shared for both new and resumed) ────────
    let session_id = session.session_id.clone();
    let chat_handle = match client.chat(&session_id).await {
        Ok(ch) => ch,
        Err(e) => {
            eprintln!("Failed to start chat: {}", e);
            std::process::exit(1);
        }
    };

    // Send join message so daemon sends history immediately (before first UserInput)
    chat_handle.send_join();

    let model = cli.model.clone().unwrap_or_else(|| session.model.clone());
    let model_key = session.model_key.clone();
    let sid_for_display = session.session_id.clone();
    if let Err(e) = event::run(
        session_id,
        chat_handle,
        model.clone(),
        model_key,
        client,
        addr.clone(),
        session.project_path.as_str(),
        session.available_models.clone(),
        session.model_keys.clone(),
        notify_engine,
    )
    .await
    {
        eprintln!("Event loop error: {}", e);
    }

    eprintln!("Session closed: {}", sid_for_display);
}

/// 解析 daemon 地址：`--addr` 优先；否则用配置里的 `[daemon].listen_addr`；
/// 配置加载失败时 `load_config` 已回退默认配置，因此这里总能拿到值。
fn resolve_addr(cli_addr: Option<String>, config: &visp_config::DaemonConfig) -> String {
    cli_addr.unwrap_or_else(|| config.daemon.listen_addr.clone())
}

#[cfg(test)]
mod addr_tests {
    use super::*;

    #[test]
    fn addr_falls_back_to_config_listen_addr() {
        let mut config = visp_config::DaemonConfig::default();
        config.daemon.listen_addr = "127.0.0.1:51051".into();
        assert_eq!(resolve_addr(None, &config), "127.0.0.1:51051");
    }

    #[test]
    fn explicit_addr_wins_over_config() {
        let mut config = visp_config::DaemonConfig::default();
        config.daemon.listen_addr = "127.0.0.1:51051".into();
        assert_eq!(
            resolve_addr(Some("[::1]:9999".into()), &config),
            "[::1]:9999"
        );
    }
}
