use serde_json::json;

use super::*;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::UsageRequestOptions;
use crate::openai::usage::UsageSemantics;
use visp_core::provider::CacheSemantics;

#[test]
fn test_kimi_profile_defaults() {
    let p = super::KimiProfile::new();
    // 标准 OpenAI 流式形态：独立用量块 + running-total，默认扩展点即适用。
    assert_eq!(p.usage_semantics(), UsageSemantics::Cumulative);
    // Kimi 口径：prompt_tokens = 缓读 + 缓写 + 未缓存，已含全部缓存。
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
    assert_eq!(
        p.usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
    assert_eq!(p.reasoning_echo_policy(), ReasoningEchoPolicy::Passthrough);
}

#[test]
fn test_map_cache_fields_cached_and_cache_write_tokens() {
    let p = super::KimiProfile::new();
    let raw = json!({
        "prompt_tokens": 19,
        "completion_tokens": 11,
        "total_tokens": 30,
        "prompt_tokens_details": { "cached_tokens": 3, "cache_write_tokens": 5 },
        "completion_tokens_details": { "reasoning_tokens": 0 },
    });
    assert_eq!(p.map_cache_fields(&raw), (3, 5));
}

#[test]
fn test_map_cache_fields_cache_write_only() {
    let p = super::KimiProfile::new();
    let raw = json!({
        "prompt_tokens": 19,
        "prompt_tokens_details": { "cache_write_tokens": 7 },
    });
    assert_eq!(p.map_cache_fields(&raw), (0, 7));
}

#[test]
fn test_map_cache_fields_missing_fields_fill_zero() {
    let p = super::KimiProfile::new();
    let raw = json!({ "prompt_tokens": 19, "completion_tokens": 11 });
    assert_eq!(p.map_cache_fields(&raw), (0, 0));
}

#[test]
fn test_map_cache_fields_zero_values() {
    let p = super::KimiProfile::new();
    // 官方示例：两明细均为 0（无缓存命中/写入）。
    let raw = json!({
        "prompt_tokens_details": { "cached_tokens": 0, "cache_write_tokens": 0 },
    });
    assert_eq!(p.map_cache_fields(&raw), (0, 0));
}

#[test]
fn test_map_cache_fields_anthropic_style_fallback() {
    let p = super::KimiProfile::new();
    // Kimi Context Caching 文档给出 Anthropic 风格字段对应关系，作为回退。
    let raw = json!({
        "input_tokens": 19,
        "cache_read_input_tokens": 3,
        "cache_creation_input_tokens": 5,
    });
    assert_eq!(p.map_cache_fields(&raw), (3, 5));
}

#[test]
fn test_extract_chunk_usage_then_map_cache_fields() {
    let p = super::KimiProfile::new();
    // 官方流式文档中的独立用量块（choices: []）。
    let chunk = json!({
        "id": "cmpl-1305b94c570f447fbde3180560736287",
        "object": "chat.completion.chunk",
        "choices": [],
        "usage": {
            "prompt_tokens": 19,
            "completion_tokens": 11,
            "total_tokens": 30,
            "prompt_tokens_details": { "cached_tokens": 3, "cache_write_tokens": 5 },
            "completion_tokens_details": { "reasoning_tokens": 0 },
        },
    });
    let raw = p.extract_chunk_usage(&chunk).expect("usage chunk");
    // B1：input 保持厂商原始总量，不叠加 cache。
    assert_eq!(raw.input_tokens, 19);
    assert_eq!(raw.output_tokens, 11);
    // D7：提取阶段 cache 恒 0，由 map_cache_fields 单一来源填写。
    assert_eq!(raw.cache_read_input_tokens, 0);
    assert_eq!(raw.cache_creation_input_tokens, 0);
    assert_eq!(raw.raw_usage, chunk["usage"]);
    assert_eq!(p.map_cache_fields(&raw.raw_usage), (3, 5));
}
