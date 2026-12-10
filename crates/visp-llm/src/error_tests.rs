use super::*;

/// 断言分类结果为 ContextOverflow 且 provider 字段正确。
fn assert_overflow(err: LlmError, provider: &str) {
    match err {
        LlmError::ContextOverflow {
            provider: p,
            message,
        } => {
            assert_eq!(p, provider);
            assert!(!message.is_empty(), "message 不应丢失原始错误信息");
        }
        other => panic!("期望 ContextOverflow，实际 {:?}", other),
    }
}

/// 断言分类结果仍为普通 Api 错误且保留原始 message。
fn assert_api(err: LlmError, status: u16, body: &str) {
    match err {
        LlmError::Api { status: s, message } => {
            assert_eq!(s, status);
            assert_eq!(message, body);
        }
        other => panic!("期望 Api，实际 {:?}", other),
    }
}

#[test]
fn openai_context_length_exceeded_is_overflow() {
    let body = r#"{"error":{"message":"This model's maximum context length is 128000 tokens. However, your messages resulted in 150000 tokens.","type":"invalid_request_error","param":null,"code":"context_length_exceeded"}}"#;
    assert_overflow(classify_api_error("openai", 400, body), "openai");
}

#[test]
fn openai_maximum_context_length_is_overflow() {
    let body = r#"{"error":{"message":"This model's maximum context length is 8192 tokens","type":"invalid_request_error"}}"#;
    assert_overflow(classify_api_error("openai", 400, body), "openai");
}

#[test]
fn anthropic_prompt_too_long_is_overflow() {
    let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 210000 tokens > 200000 maximum"}}"#;
    assert_overflow(classify_api_error("anthropic", 400, body), "anthropic");
}

#[test]
fn generic_413_context_length_is_overflow() {
    let body = "Request entity too large: context length exceeded";
    assert_overflow(classify_api_error("custom", 413, body), "custom");
}

#[test]
fn generic_token_limit_is_overflow() {
    let body = r#"{"error":{"message":"you have exceeded the token limit for this model"}}"#;
    assert_overflow(classify_api_error("deepseek", 400, body), "deepseek");
}

#[test]
fn uppercase_mixed_body_matches() {
    let body = r#"{"error":{"message":"PROMPT IS TOO LONG for this model"}}"#;
    assert_overflow(classify_api_error("anthropic", 400, body), "anthropic");
}

#[test]
fn ordinary_400_is_not_overflow() {
    let body = r#"{"error":{"type":"invalid_request_error","message":"bad param: temperature must be <= 2"}}"#;
    assert_api(classify_api_error("openai", 400, body), 400, body);
}

#[test]
fn non_400_status_is_not_overflow() {
    // 500 + "context length" 字样不应误判
    let body = r#"{"error":{"message":"upstream error while computing context length"}}"#;
    assert_api(classify_api_error("openai", 500, body), 500, body);
}

#[test]
fn auth_status_is_not_overflow() {
    let body = r#"{"error":{"message":"invalid api key"}}"#;
    assert_api(classify_api_error("anthropic", 401, body), 401, body);
}
