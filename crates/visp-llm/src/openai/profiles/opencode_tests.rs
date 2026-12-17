use super::{DEFAULT_BASE_URL, GO_DEFAULT_BASE_URL, OpencodeProfile};
use crate::openai::OpenAiProvider;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::UsageSemantics;
use serde_json::json;
use visp_config::LlmConfig;

fn provider(protocol: &str, base_url: Option<String>) -> OpenAiProvider {
    let profile = OpencodeProfile::for_protocol(protocol);
    let base = base_url.unwrap_or_else(|| {
        profile
            .default_base_url()
            .expect("opencode profile always has a default base_url")
            .to_string()
    });
    OpenAiProvider::with_base_url("sk-test".to_string(), base, Box::new(profile))
}

#[test]
fn test_default_base_url_not_versioned() {
    // opencode zen 主通道 base_url 结尾是 zen/（非 vN 版本段），
    // OpenAiProvider 的 is_versioned_base_url 会追加 /v1/chat/completions，
    // 最终 URL 为 https://opencode.ai/zen/v1/chat/completions。
    let last_seg = DEFAULT_BASE_URL
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap();
    assert!(
        !(last_seg.starts_with('v') && last_seg[1..].chars().all(|c| c.is_ascii_digit())),
        "default base_url must NOT end with a version segment, got: {DEFAULT_BASE_URL}"
    );
}

#[test]
fn test_default_base_url_is_versioned() {
    // models.dev 上 opencode-go 的 api 为 https://opencode.ai/zen/go/v1，
    // 结尾是版本段（v1），OpenAiProvider 的 is_versioned_base_url 直接拼接
    // /chat/completions，最终 URL 为
    // https://opencode.ai/zen/go/v1/chat/completions。
    let last_seg = GO_DEFAULT_BASE_URL
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap();
    assert!(
        last_seg.starts_with('v') && last_seg[1..].chars().all(|c| c.is_ascii_digit()),
        "default base_url must end with a version segment, got: {GO_DEFAULT_BASE_URL}"
    );
}

#[test]
fn test_provider_created_via_lib() {
    // Smoke test: provider 可构造且可作为 trait 对象使用
    use std::sync::Arc;
    use visp_core::provider::LlmProvider;
    let p: Arc<dyn LlmProvider> = Arc::new(provider("opencode", None));
    let _ = &p;
}

#[test]
fn test_provider_with_custom_base_url() {
    let p = provider("opencode", Some("https://example.com/zen/".to_string()));
    let _ = &p;

    let p = provider(
        "opencode-go",
        Some("https://example.com/zen/go/v1".to_string()),
    );
    let _ = &p;
}

#[test]
fn test_provider_declares_opencode_session_header() {
    // opencode 网关要求 x-opencode-session 头；header 由 Profile 在
    // 每个请求构建时从 config.session_id 解析（见下方 Profile 用例）。
    let p = provider("opencode", None);
    let _ = p;

    let p = provider("opencode-go", None);
    let _ = p;
}

#[test]
fn test_metadata_protocol_defaults_to_opencode() {
    let p = provider("opencode", None).with_provider_metadata("opencode", None, "openai");
    assert_eq!(p.metadata_labels(), ("opencode", "opencode"));
}

#[test]
fn test_metadata_protocol_can_be_opencode_go() {
    // 同一实现服务两个 protocol 字符串，工厂按配置覆盖。
    let p = provider("opencode", None).with_provider_metadata("opencode-go", None, "openai");
    assert_eq!(p.metadata_labels(), ("opencode-go", "opencode-go"));
}

#[test]
fn test_provider_uses_fill_missing_reasoning_policy() {
    // opencode zen 网关（Console Go）在 thinking 模式下要求历史中 assistant 消息的
    // reasoning_content 保持一致，因此 OpencodeProfile 必须使用 FillMissing 策略。
    let p = provider("opencode", None);
    assert_eq!(p.reasoning_policy(), ReasoningEchoPolicy::FillMissing);
}

#[test]
fn test_provider_forwards_profile_cache_semantics() {
    use visp_core::provider::{CacheSemantics, LlmProvider};
    let p = provider("opencode", None);
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
}

#[test]
fn test_profile_declares_opencode_usage_and_reasoning_differences() {
    use visp_core::provider::CacheSemantics;
    let profile = OpencodeProfile::for_protocol("opencode");
    assert_eq!(profile.usage_request_options(), UsageRequestOptions::None);
    assert_eq!(profile.usage_semantics(), UsageSemantics::Cumulative);
    assert_eq!(profile.cache_semantics(), CacheSemantics::IncludedInInput);
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::FillMissing
    );
}

#[test]
fn test_profile_parses_string_cost_from_top_level() {
    // opencode zen 的 cost 位于非标准帧顶层，且为字符串数字。
    let profile = OpencodeProfile::for_protocol("opencode");
    let chunk = json!({"choices": [], "cost": "0.00123"});
    let raw = profile
        .extract_chunk_usage(&chunk)
        .expect("cost-only frame should yield usage");
    let cost = raw.cost.expect("cost should be parsed");
    assert!((cost - 0.00123).abs() < f64::EPSILON);
    assert_eq!(raw.input_tokens, 0);
    assert_eq!(raw.output_tokens, 0);
}

#[test]
fn test_profile_parses_numeric_cost_from_usage_object() {
    // 上游透传形态：cost 挂在 usage 对象内，也接受 JSON 数字。
    let profile = OpencodeProfile::for_protocol("opencode");
    let chunk = json!({
        "choices": [],
        "usage": {"prompt_tokens": 10, "completion_tokens": 2, "cost": 0.5}
    });
    let raw = profile
        .extract_chunk_usage(&chunk)
        .expect("usage frame should yield usage");
    assert_eq!(raw.input_tokens, 10);
    assert_eq!(raw.output_tokens, 2);
    assert_eq!(raw.cost, Some(0.5));
}

#[test]
fn test_profile_extra_headers_include_session_when_present() {
    let profile = OpencodeProfile::for_protocol("opencode");
    let config = LlmConfig {
        session_id: Some("sess-123".to_string()),
        ..LlmConfig::default()
    };
    assert_eq!(
        profile.extra_headers(&config),
        vec![("x-opencode-session".to_string(), "sess-123".to_string())]
    );
}

#[test]
fn test_profile_extra_headers_skip_when_session_missing() {
    let profile = OpencodeProfile::for_protocol("opencode");
    let config = LlmConfig::default();
    assert!(profile.extra_headers(&config).is_empty());
}

#[test]
fn test_profile_default_base_url_selects_per_protocol() {
    assert_eq!(
        OpencodeProfile::for_protocol("opencode").default_base_url(),
        Some(DEFAULT_BASE_URL)
    );
    assert_eq!(
        OpencodeProfile::for_protocol("opencode-go").default_base_url(),
        Some(GO_DEFAULT_BASE_URL)
    );
    assert_ne!(DEFAULT_BASE_URL, GO_DEFAULT_BASE_URL);
}

// --- opencode-go 用例（并入本文件） ---

#[test]
fn test_go_profile_reuses_opencode_behavior() {
    // D4：两个 protocol 合并到同一 Profile，行为完全一致。
    let profile = OpencodeProfile::for_protocol("opencode-go");
    assert_eq!(profile.usage_request_options(), UsageRequestOptions::None);
    assert_eq!(profile.usage_semantics(), UsageSemantics::Cumulative);
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::FillMissing
    );
}

#[test]
fn test_go_profile_selects_go_endpoint() {
    let profile = OpencodeProfile::for_protocol("opencode-go");
    assert_eq!(profile.default_base_url(), Some(GO_DEFAULT_BASE_URL));
    assert_ne!(GO_DEFAULT_BASE_URL, DEFAULT_BASE_URL);
}

#[test]
fn test_go_profile_extra_headers_include_session_when_present() {
    let profile = OpencodeProfile::for_protocol("opencode-go");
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
    let profile = OpencodeProfile::for_protocol("opencode-go");
    assert!(profile.extra_headers(&LlmConfig::default()).is_empty());
}
