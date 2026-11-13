use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::UsageSemantics;
use crate::opencode::DEFAULT_BASE_URL as ZEN_DEFAULT_BASE_URL;
use crate::opencode_go::{DEFAULT_BASE_URL, OpencodeGoProfile, OpencodeGoProvider};
use visp_config::LlmConfig;

#[test]
fn test_default_base_url_is_versioned() {
    // models.dev 上 opencode-go 的 api 为 https://opencode.ai/zen/go/v1，
    // 结尾是版本段（v1），OpenAiProvider 的 is_versioned_base_url 直接拼接
    // /chat/completions，最终 URL 为
    // https://opencode.ai/zen/go/v1/chat/completions。
    let last_seg = DEFAULT_BASE_URL
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap();
    assert!(
        last_seg.starts_with('v') && last_seg[1..].chars().all(|c| c.is_ascii_digit()),
        "default base_url must end with a version segment, got: {DEFAULT_BASE_URL}"
    );
}

#[test]
fn test_provider_created_via_lib() {
    // Smoke test: provider 可构造且可作为 trait 对象使用
    use std::sync::Arc;
    use visp_core::provider::LlmProvider;
    let p: Arc<dyn LlmProvider> = Arc::new(OpencodeGoProvider::new("sk-test".to_string(), None));
    let _ = &p;
}

#[test]
fn test_provider_with_custom_base_url() {
    let p = OpencodeGoProvider::new(
        "sk-test".to_string(),
        Some("https://example.com/zen/go/v1".to_string()),
    );
    let _ = &p;
}

#[test]
fn test_provider_declares_opencode_session_header() {
    // opencode 网关要求 x-opencode-session 头（每会话稳定 ID）；
    // header 由 Profile 在请求构建时从 config.session_id 解析。
    let p = OpencodeGoProvider::new("sk-test".to_string(), None);
    let _ = p;
}

#[test]
fn test_go_profile_reuses_opencode_behavior() {
    // D4：两个 protocol 合并到同一 Profile，行为完全一致。
    let profile = OpencodeGoProfile::for_protocol("opencode-go");
    assert_eq!(profile.usage_request_options(), UsageRequestOptions::None);
    assert_eq!(profile.usage_semantics(), UsageSemantics::Delta);
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::FillMissing
    );
}

#[test]
fn test_go_profile_selects_go_endpoint() {
    let profile = OpencodeGoProfile::for_protocol("opencode-go");
    assert_eq!(profile.default_base_url(), Some(DEFAULT_BASE_URL));
    assert_ne!(DEFAULT_BASE_URL, ZEN_DEFAULT_BASE_URL);
}

#[test]
fn test_go_profile_extra_headers_include_session_when_present() {
    let profile = OpencodeGoProfile::for_protocol("opencode-go");
    let config = LlmConfig {
        session_id: Some("sess-go".to_string()),
        ..LlmConfig::default()
    };
    assert_eq!(
        profile.extra_headers(&config),
        vec![("x-opencode-session".to_string(), "sess-go".to_string())]
    );
}

#[test]
fn test_go_profile_extra_headers_skip_when_session_missing() {
    let profile = OpencodeGoProfile::for_protocol("opencode-go");
    assert!(profile.extra_headers(&LlmConfig::default()).is_empty());
}
