//! Transport 工厂函数
//!
//! 封装 rmcp transport 的创建逻辑，根据配置创建 stdio 或 Streamable HTTP transport。

use std::collections::HashMap;
#[cfg(windows)]
use std::path::Path;

use rmcp::transport::TokioChildProcess;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

use crate::config::McpTransport;
use crate::error::McpError;

/// Build a child command for an MCP stdio server.
///
/// On Windows, package-manager entry points such as `npx` and `pnpm` are
/// commonly installed as `.cmd` files. `CreateProcess` does not reliably
/// launch those scripts directly, so route the known script commands through
/// `cmd.exe /C`. Native executables (for example `python` or `node`) keep the
/// direct process path.
fn stdio_command(command: &str, args: &[String]) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let name = Path::new(command)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(command)
            .trim_end_matches(".cmd")
            .trim_end_matches(".bat")
            .to_ascii_lowercase();
        if matches!(name.as_str(), "npm" | "npx" | "pnpm" | "yarn")
            || command.to_ascii_lowercase().ends_with(".cmd")
            || command.to_ascii_lowercase().ends_with(".bat")
        {
            let mut cmd = tokio::process::Command::new("cmd.exe");
            cmd.args(["/D", "/S", "/C", command]);
            cmd.args(args);
            return cmd;
        }
    }

    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args);
    cmd
}

/// 创建 stdio transport（子进程方式）
///
/// daemon 以子进程方式启动 MCP 服务器，通过 stdin/stdout 通信。
pub fn create_stdio_transport(config: &McpTransport) -> Result<TokioChildProcess, McpError> {
    match config {
        McpTransport::Stdio { command, args, env } => {
            let mut cmd = stdio_command(command, args);
            // 设置环境变量（继承当前环境 + 叠加配置中的 env）
            if !env.is_empty() {
                cmd.envs(env);
            }
            // 确保当 Child handle 被 drop 时杀掉子进程，防止孤儿进程
            cmd.kill_on_drop(true);

            TokioChildProcess::new(cmd).map_err(|e| {
                McpError::Transport(format!(
                    "failed to spawn child process '{}': {}",
                    command, e
                ))
            })
        }
        _ => Err(McpError::Transport(
            "expected Stdio transport config".into(),
        )),
    }
}

/// 创建 Streamable HTTP transport（连接已有 MCP 服务器）
///
/// 通过 HTTP Streamable 连接已运行的 MCP 服务器。
/// 注：rmcp 3.x 已移除旧版 SSE-only 客户端，`type = "sse"` 的配置同样
/// 走 Streamable HTTP（主流 MCP 服务器均兼容）。
pub fn create_http_transport(
    url: &str,
    headers: &HashMap<String, String>,
) -> Result<rmcp::transport::StreamableHttpClientTransport<reqwest::Client>, McpError> {
    let mut config = StreamableHttpClientTransportConfig::with_uri(url);

    if !headers.is_empty() {
        let mut custom_headers = HashMap::new();
        for (key, value) in headers {
            let name = http::HeaderName::from_bytes(key.as_bytes())
                .map_err(|e| McpError::Transport(format!("invalid header name '{key}': {e}")))?;
            let val = http::HeaderValue::from_str(value).map_err(|e| {
                McpError::Transport(format!("invalid header value for '{key}': {e}"))
            })?;
            custom_headers.insert(name, val);
        }
        config = config.custom_headers(custom_headers);
    }

    Ok(rmcp::transport::StreamableHttpClientTransport::from_config(
        config,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::McpTransport;

    fn echo_transport(env: HashMap<String, String>) -> McpTransport {
        if cfg!(windows) {
            McpTransport::Stdio {
                command: "cmd.exe".into(),
                args: vec!["/D".into(), "/C".into(), "echo hello".into()],
                env,
            }
        } else {
            McpTransport::Stdio {
                command: "echo".into(),
                args: vec!["hello".into()],
                env,
            }
        }
    }

    #[tokio::test]
    async fn test_create_stdio_transport_simple_command() {
        let transport = echo_transport(HashMap::new());
        let result = create_stdio_transport(&transport);
        assert!(
            result.is_ok(),
            "should create TokioChildProcess: {:?}",
            result.err()
        );
    }

    #[tokio::test]
    async fn test_create_stdio_transport_with_env() {
        let mut env = HashMap::new();
        env.insert("MCP_KEY".into(), "secret".into());
        let transport = echo_transport(env);
        let result = create_stdio_transport(&transport);
        assert!(result.is_ok());
    }

    #[test]
    fn test_create_stdio_transport_from_sse_config() {
        let transport = McpTransport::Sse {
            url: "http://localhost:3000/mcp".into(),
            headers: HashMap::new(),
        };
        let result = create_stdio_transport(&transport);
        assert!(result.is_err());
        match result {
            Err(McpError::Transport(msg)) => {
                assert!(msg.contains("expected Stdio"));
            }
            _ => panic!("expected Transport error"),
        }
    }

    #[test]
    fn test_create_stdio_transport_nonexistent_command() {
        let transport = McpTransport::Stdio {
            command: "nonexistent-binary-xyz".into(),
            args: vec![],
            env: HashMap::new(),
        };
        let result = create_stdio_transport(&transport);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_create_http_transport_simple() {
        let result = create_http_transport("http://localhost:3000/mcp", &HashMap::new());
        assert!(result.is_ok(), "transport creation should succeed lazily");
    }

    #[tokio::test]
    async fn test_create_http_transport_with_headers() {
        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer sk-test".into());
        let result = create_http_transport("http://localhost:3000/mcp", &headers);
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_http_transport_invalid_header_name() {
        let mut headers = HashMap::new();
        headers.insert("invalid header name with spaces".into(), "value".into());
        let result = create_http_transport("http://localhost:3000/mcp", &headers);
        assert!(result.is_err());
        match result {
            Err(McpError::Transport(msg)) => {
                assert!(msg.contains("invalid header name"));
            }
            _ => panic!("expected Transport error"),
        }
    }

    #[test]
    fn test_create_http_transport_invalid_header_value() {
        let mut headers = HashMap::new();
        headers.insert("X-Custom".into(), "bad\nvalue".into());
        let result = create_http_transport("http://localhost:3000/mcp", &headers);
        assert!(result.is_err());
    }
}
