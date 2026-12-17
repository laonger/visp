use serde_json::json;

use visp_config::LlmConfig;

use super::{BigModelProfile, DEFAULT_BASE_URL, clamp_temperature};
use crate::openai::OpenAiProvider;
use crate::openai::build_openai_request_with_profile;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use visp_core::provider::CacheSemantics;

fn provider(api_key: &str, base_url: Option<String>) -> OpenAiProvider {
    let base = base_url.unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    OpenAiProvider::with_base_url(api_key.to_string(), base, Box::new(BigModelProfile::new()))
}

#[test]
fn test_clamp_temperature_high() {
    assert_eq!(clamp_temperature(1.5), 1.0);
}

#[test]
fn test_clamp_temperature_low() {
    assert_eq!(clamp_temperature(-0.5), 0.0);
}

#[test]
fn test_clamp_temperature_in_range() {
    assert_eq!(clamp_temperature(0.7), 0.7);
}

#[test]
fn test_default_base_url_is_versioned() {
    // 智谱 base_url 以 v4 结尾，OpenAiProvider 的 is_versioned_base_url
    // 会识别它，URL 组装为 {base}/chat/completions 而非追加 /v1。
    assert!(DEFAULT_BASE_URL.ends_with("/v4"));
}

#[test]
fn test_provider_created_via_lib() {
    // Smoke test: provider 可构造且可作为 trait 对象使用
    use std::sync::Arc;
    use visp_core::provider::LlmProvider;
    let p: Arc<dyn LlmProvider> = Arc::new(provider("sk-test", None));
    let _ = &p;
}

#[test]
fn test_provider_with_custom_base_url() {
    let p = provider("sk-test", Some("https://example.com/v4".to_string()));
    let _ = &p;
}

#[test]
fn test_metadata_protocol_defaults_to_bigmodel() {
    // 工厂按 LlmModelConfig.protocol 注入；未显式配置 provider 时回落 protocol。
    let p = provider("sk-test", None).with_provider_metadata("bigmodel", None, "openai");
    assert_eq!(p.metadata_labels(), ("bigmodel", "bigmodel"));
}

#[test]
fn test_metadata_provider_from_config() {
    // 工厂按 LlmModelConfig.provider 注入厂商名。
    let p = provider("sk-test", None).with_provider_metadata(
        "bigmodel",
        Some("Zhipu".to_string()),
        "openai",
    );
    assert_eq!(p.metadata_labels(), ("bigmodel", "Zhipu"));
}

#[test]
fn test_metadata_wire() {
    // 工厂把构造期 wire 透传给基类。
    let p = provider("sk-test", None).with_provider_metadata("bigmodel", None, "anthropic");
    assert_eq!(p.metadata_wire(), "anthropic");
    let default = provider("sk-test", None).with_provider_metadata("bigmodel", None, "openai");
    assert_eq!(default.metadata_wire(), "openai");
}

// --- Profile 扩展点 ---

#[test]
fn test_profile_usage_request_options_none() {
    // GLM 流式 usage 无需 opt-in 必定上报；请求不携带 stream_options。
    let p = BigModelProfile::new();
    assert_eq!(p.usage_request_options(), UsageRequestOptions::None);
    // OpenAI 系口径：prompt_tokens 已含 cached_tokens 子集。
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
}

fn build_request(temperature: f64) -> serde_json::Value {
    let config = LlmConfig {
        model: "glm-5.3".to_string(),
        temperature,
        ..Default::default()
    };
    build_openai_request_with_profile(&[], &[], &config, &BigModelProfile::new())
}

#[test]
fn test_request_body_clamps_temperature_high() {
    let req = build_request(1.5);
    assert_eq!(req["temperature"], 1.0);
}

#[test]
fn test_request_body_clamps_temperature_low() {
    let req = build_request(-0.5);
    assert_eq!(req["temperature"], 0.0);
}

#[test]
fn test_request_body_keeps_in_range_temperature() {
    let req = build_request(0.7);
    assert_eq!(req["temperature"], 0.7);
}

#[test]
fn test_request_body_omits_stream_options() {
    // D9：Profile 声明 None 后基类不注入任何 usage 请求参数。
    let req = build_request(0.7);
    assert!(req.get("stream_options").is_none());
    assert!(req.get("chunk_include_usage").is_none());
}

#[test]
fn test_adjust_clamp_does_not_disturb_extra_passthrough() {
    // D15：extra 透传在前、厂商修正在后；clamp 只改 temperature，
    // 不覆盖/删除用户透传参数。
    let config = LlmConfig {
        model: "glm-5.3".to_string(),
        temperature: 1.5,
        extra: [("top_p".to_string(), "0.9".to_string())]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let req = build_openai_request_with_profile(&[], &[], &config, &BigModelProfile::new());
    assert_eq!(req["temperature"], 1.0);
    assert_eq!(req["top_p"], 0.9);
}

#[test]
fn test_extract_chunk_usage_tail_chunk_keeps_raw_usage() {
    // 调研文档 GLM 流式形态 B：usage 挂在带 finish_reason 的尾内容 chunk。
    let p = BigModelProfile::new();
    let chunk = json!({
        "id": "1",
        "created": 1677652288,
        "model": "glm-5.3",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "delta": {"role": "assistant", "content": ""}
        }],
        "usage": {
            "prompt_tokens": 8,
            "completion_tokens": 262,
            "total_tokens": 270,
            "prompt_tokens_details": {"cached_tokens": 0}
        }
    });

    let raw = p.extract_chunk_usage(&chunk).expect("tail chunk usage");
    assert_eq!(raw.input_tokens, 8);
    assert_eq!(raw.output_tokens, 262);
    // 提取阶段 cache 两字段恒为 0（D7）。
    assert_eq!(raw.cache_read_input_tokens, 0);
    assert_eq!(raw.cache_creation_input_tokens, 0);
    // raw_usage 原样透传厂商 usage 对象。
    assert_eq!(raw.raw_usage, chunk["usage"]);
}

#[test]
fn test_map_cache_fields_reads_glm_cached_tokens() {
    let p = BigModelProfile::new();
    let raw_usage = json!({
        "prompt_tokens": 1024,
        "completion_tokens": 64,
        "prompt_tokens_details": {"cached_tokens": 256}
    });
    assert_eq!(p.map_cache_fields(&raw_usage), (256, 0));
}

#[test]
fn test_extract_chunk_usage_without_usage_returns_none() {
    let p = BigModelProfile::new();
    let chunk = json!({
        "id": "1",
        "choices": [{"index": 0, "delta": {"content": "Spring"}}]
    });
    assert!(p.extract_chunk_usage(&chunk).is_none());
}
