//! DashScope Profile 测试：确认全部扩展点取默认（= OpenAI 官方行为）。
//!
//! 依据：设计文档 §3.3「dashscope：兼容模式同默认」、调研文档
//! `docs/learn/llm-usage-reporting-vendors.md` §3.1（兼容模式 last-chunk
//! usage、`stream_options.include_usage`）。

use super::DashScopeProfile;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::UsageSemantics;
use serde_json::json;
use visp_core::provider::CacheSemantics;

fn profile() -> DashScopeProfile {
    DashScopeProfile::new()
}

#[test]
fn test_dashscope_profile_defaults() {
    let p = profile();
    assert_eq!(p.usage_semantics(), UsageSemantics::Cumulative);
    // 兼容模式同 OpenAI 默认：prompt_tokens 已含 cached_tokens 子集。
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
}

#[test]
fn test_usage_request_options_is_stream_options() {
    // 兼容模式与 OpenAI 相同：带 stream_options.include_usage = true
    assert_eq!(
        profile().usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
}

#[test]
fn test_usage_semantics_cumulative() {
    // 兼容模式 usage 只在最后一个 chunk 出现一次（累计快照）
    assert_eq!(profile().usage_semantics(), UsageSemantics::Cumulative);
}

#[test]
fn test_reasoning_echo_policy_is_passthrough() {
    assert_eq!(
        profile().reasoning_echo_policy(),
        ReasoningEchoPolicy::Passthrough
    );
}

#[test]
fn test_default_base_url_is_none() {
    // 兼容模式 base_url 由配置必填（aliyun 根地址 + /compatible-mode/v1），
    // Profile 不提供默认端点，不放松必填校验。
    assert_eq!(profile().default_base_url(), None);
}

#[test]
fn test_extra_headers_is_empty() {
    let config = visp_config::LlmConfig::default();
    assert!(profile().extra_headers(&config).is_empty());
}

#[test]
fn test_adjust_request_body_is_identity() {
    let mut body = json!({"model": "qwen-plus", "temperature": 0.7});
    let before = body.clone();
    profile().adjust_request_body(&mut body);
    assert_eq!(body, before);
}

#[test]
fn test_extract_chunk_usage_form_a_independent_usage_chunk() {
    // 兼容模式 last chunk：choices 为 []，usage 在顶层
    let chunk = json!({
        "id": "chatcmpl-x",
        "choices": [],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 20,
            "total_tokens": 30,
            "prompt_tokens_details": {"cached_tokens": 0}
        }
    });
    let raw = profile().extract_chunk_usage(&chunk).expect("usage");
    assert_eq!(raw.input_tokens, 10);
    assert_eq!(raw.output_tokens, 20);
    // 提取阶段 cache 两字段恒为 0（D7）
    assert_eq!(raw.cache_read_input_tokens, 0);
    assert_eq!(raw.cache_creation_input_tokens, 0);
    // raw_usage 原样透传
    assert_eq!(raw.raw_usage, chunk["usage"]);
}

#[test]
fn test_extract_chunk_usage_form_b_tail_chunk_with_usage() {
    let chunk = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 7}
    });
    let raw = profile().extract_chunk_usage(&chunk).expect("usage");
    assert_eq!((raw.input_tokens, raw.output_tokens), (5, 7));
}

#[test]
fn test_extract_chunk_usage_ignores_content_chunk() {
    let chunk = json!({
        "choices": [{"index": 0, "delta": {"content": "你好"}}],
        "usage": null
    });
    assert!(profile().extract_chunk_usage(&chunk).is_none());
}

#[test]
fn test_map_cache_fields_default_prompt_tokens_details() {
    let raw = json!({"prompt_tokens_details": {"cached_tokens": 42}});
    assert_eq!(profile().map_cache_fields(&raw), (42, 0));
}

#[test]
fn test_extract_cost_top_level_wins() {
    let chunk = json!({"cost": 0.5, "usage": {"cost": 0.9}});
    let headers = reqwest::header::HeaderMap::new();
    assert_eq!(profile().extract_cost(&chunk, &headers), Some(0.5));
}
