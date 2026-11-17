use std::error::Error as StdError;

/// 从 HTTP 响应头解析 `Retry-After` 秒数
pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
}

/// 构建共享的 reqwest Client（含超时配置）
///
/// 不设置总请求超时：流式响应可能持续很久，且 mid-stream stall 由
/// TCP keepalive 负责检测，总超时会导致长响应被误杀。
///
/// `pool_idle_timeout` 显式设为 90s：多数 LLM 网关/代理的空闲连接保活
/// 窗口在 60–120s，reqwest 默认无限期复用空闲连接，会拿到已被对端
/// 静默关闭的连接，表现为 mid-stream "error decoding response body"。
pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .tcp_keepalive(std::time::Duration::from_secs(60))
        .pool_idle_timeout(std::time::Duration::from_secs(90))
        .build()
        .expect("failed to build reqwest Client")
}

/// 展开 reqwest 错误的完整 source 链。
///
/// `e.to_string()` 只会给出 reqwest 顶层文案（如 "error decoding response
/// body"），丢失底层 hyper 错误（connection reset / premature EOF 等），
/// 导致日志无法区分真正的断连原因。此函数逐层拼接 source 链。
pub fn reqwest_error_chain(e: &reqwest::Error) -> String {
    let mut chain = vec![e.to_string()];
    let mut src: Option<&dyn StdError> = e.source();
    while let Some(s) = src {
        chain.push(format!("caused by: {s}"));
        src = s.source();
    }
    chain.join(": ")
}
