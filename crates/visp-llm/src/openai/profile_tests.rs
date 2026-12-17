//! `OpenAiCompatProfile` 默认实现的测试（计划步骤 1b）。

use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use visp_config::LlmConfig;

use super::OpenAiCompatProfile;
use super::UsageRequestOptions;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::usage::UsageSemantics;

/// 全部走默认实现的 Profile（= OpenAI 官方行为）。
struct Defaults;

impl OpenAiCompatProfile for Defaults {}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).expect("valid json")
}

#[test]
fn default_extract_handles_form_a_and_form_b() {
    let profile = Defaults;

    // 形态 A：choices:[] 独立用量块。
    let form_a = parse(
        r#"{"id":"chatcmpl-1","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50}}"#,
    );
    let a = profile.extract_chunk_usage(&form_a).expect("form A usage");
    assert_eq!(a.input_tokens, 100);
    assert_eq!(a.output_tokens, 50);
    assert_eq!(a.raw_usage["prompt_tokens"], 100);

    // 形态 B：尾内容 chunk 同时挂 usage。
    let form_b = parse(
        r#"{"choices":[{"delta":{"content":"hi"},"index":0}],"usage":{"prompt_tokens":20,"completion_tokens":7}}"#,
    );
    let b = profile.extract_chunk_usage(&form_b).expect("form B usage");
    assert_eq!(b.input_tokens, 20);
    assert_eq!(b.output_tokens, 7);

    // 无 usage 的普通内容 chunk 返回 None。
    let plain = parse(r#"{"choices":[{"delta":{"content":"hi"},"index":0}]}"#);
    assert!(profile.extract_chunk_usage(&plain).is_none());
}

#[test]
fn extraction_leaves_cache_zero_and_passes_raw_usage_through() {
    let profile = Defaults;
    // 厂商 usage 自带 cache 字段，但提取阶段必须恒 0（D7）。
    let chunk = parse(
        r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50,"prompt_tokens_details":{"cached_tokens":40},"cache_creation_input_tokens":9}}"#,
    );
    let raw = profile.extract_chunk_usage(&chunk).expect("usage");
    assert_eq!(raw.input_tokens, 100);
    assert_eq!(raw.output_tokens, 50);
    assert_eq!(raw.cache_read_input_tokens, 0);
    assert_eq!(raw.cache_creation_input_tokens, 0);
    // raw_usage 原样透传厂商 usage 对象。
    assert_eq!(raw.raw_usage, chunk["usage"]);
}

#[test]
fn default_extract_cost_prefers_frame_top_level_then_usage() {
    let profile = Defaults;
    let headers = HeaderMap::new();

    // 帧顶层优先；字符串数字可解析。
    let both = json!({"choices":[],"cost":"0.0012","usage":{"cost":0.5}});
    assert_eq!(profile.extract_cost(&both, &headers), Some(0.0012));

    // 顶层缺失 → usage 内回退。
    let usage_only = json!({"choices":[],"usage":{"cost":0.5}});
    assert_eq!(profile.extract_cost(&usage_only, &headers), Some(0.5));

    // 均缺失 → None。
    let none = json!({"choices":[],"usage":{"prompt_tokens":1}});
    assert_eq!(profile.extract_cost(&none, &headers), None);

    // 非标准帧仅顶层 cost 时 extract 仍能产出 RawUsage。
    let cost_frame = json!({"choices":[],"cost":"0.002"});
    let raw = profile
        .extract_chunk_usage(&cost_frame)
        .expect("cost-only frame");
    assert_eq!(raw.cost, Some(0.002));
    assert_eq!(raw.input_tokens, 0);
    assert_eq!(raw.raw_usage, Value::Null);
}

#[test]
fn default_map_cache_fields_reads_prompt_tokens_details() {
    let profile = Defaults;
    let usage = json!({"prompt_tokens_details":{"cached_tokens":40}});
    assert_eq!(profile.map_cache_fields(&usage), (40, 0));

    // 缺失字段填 0（D6）。
    let empty = json!({});
    assert_eq!(profile.map_cache_fields(&empty), (0, 0));

    // Anthropic 风格回退（保持现状 openai.rs 行为）。
    let anthropic = json!({"cache_read_input_tokens":11,"cache_creation_input_tokens":5});
    assert_eq!(profile.map_cache_fields(&anthropic), (11, 5));
}

#[test]
fn defaults_match_openai_official_behaviour() {
    let profile = Defaults;
    assert_eq!(
        profile.usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
    assert_eq!(profile.usage_semantics(), UsageSemantics::Cumulative);
    // OpenAI 系口径：prompt_tokens 已含缓存，锚点只取 input。
    assert_eq!(
        profile.cache_semantics(),
        visp_core::provider::CacheSemantics::IncludedInInput
    );
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::Passthrough
    );
    assert_eq!(profile.default_base_url(), None);
}

#[test]
fn default_extract_response_usage_maps_standard_fields() {
    let profile = Defaults;
    let response = json!({
        "choices": [{"message": {"role": "assistant", "content": "hi"}}],
        "usage": {
            "prompt_tokens": 12,
            "completion_tokens": 3,
            "prompt_tokens_details": {"cached_tokens": 5},
            "cost": "0.0007"
        }
    });
    let raw = profile.extract_response_usage(&response).expect("usage");
    assert_eq!(raw.input_tokens, 12);
    assert_eq!(raw.output_tokens, 3);
    // 与流式一致：cache 留在 map_cache_fields 阶段填写（D7）。
    assert_eq!(raw.cache_read_input_tokens, 0);
    assert_eq!(raw.cache_creation_input_tokens, 0);
    assert_eq!(raw.cost, Some(0.0007));
    assert_eq!(raw.raw_usage, response["usage"]);
    // 复用 cache 映射。
    assert_eq!(profile.map_cache_fields(&raw.raw_usage), (5, 0));

    let no_usage = json!({"choices": []});
    assert!(profile.extract_response_usage(&no_usage).is_none());
}

#[test]
fn default_extra_headers_empty_and_adjust_is_identity() {
    let profile = Defaults;
    let config = LlmConfig::default();
    assert!(profile.extra_headers(&config).is_empty());

    let original = json!({
        "model": "gpt-4o",
        "messages": [{"role": "user", "content": "hi"}],
        "temperature": 1.2,
    });
    let mut body = original.clone();
    profile.adjust_request_body(&mut body);
    assert_eq!(body, original);
}
