//! API 错误分类：把"上下文溢出"类错误从普通 API 错误中区分出来。
//!
//! agent loop 需要据此在 prompt 超限时做兜底重试（清空工具输出后重发），
//! 因此各 provider 的 HTTP 错误出口统一经过 [`classify_api_error`]。

use visp_core::error::LlmError;

/// 根据 HTTP 状态码与响应体判定 API 错误类型。
///
/// 命中上下文溢出规则时返回 [`LlmError::ContextOverflow`]（provider 与原始
/// 错误信息放进字段）；否则返回原有的 [`LlmError::Api`]，行为与改动前一致。
pub fn classify_api_error(provider: &str, status: u16, body: &str) -> LlmError {
    if is_context_overflow(status, body) {
        LlmError::ContextOverflow {
            provider: provider.to_string(),
            message: body.to_string(),
        }
    } else {
        LlmError::Api {
            status,
            message: body.to_string(),
        }
    }
}

/// 上下文溢出判定（大小写不敏感子串匹配）。
///
/// 规则：
/// - OpenAI 系：400 + `context_length_exceeded` / `maximum context length`
/// - Anthropic：400 + `prompt is too long`
/// - 通用兜底：400/413 + `too long` / `context length` / `token limit` / `too many tokens`
///
/// 其余状态码（如 500）一律不判为溢出，避免误判。
fn is_context_overflow(status: u16, body: &str) -> bool {
    let lower = body.to_lowercase();
    match status {
        400 => {
            lower.contains("context_length_exceeded")
                || lower.contains("maximum context length")
                || lower.contains("prompt is too long")
                || has_generic_overflow_hint(&lower)
        }
        413 => has_generic_overflow_hint(&lower),
        _ => false,
    }
}

/// 通用溢出措辞（400/413 共用的宽松兜底）。
fn has_generic_overflow_hint(lower: &str) -> bool {
    lower.contains("too long")
        || lower.contains("context length")
        || lower.contains("token limit")
        || lower.contains("too many tokens")
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
