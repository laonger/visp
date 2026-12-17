use serde_json::json;

use super::*;
use crate::openai::profile::UsageRequestOptions;
use crate::openai::usage::UsageSemantics;
use visp_core::provider::CacheSemantics;

#[test]
fn test_deepseek_profile_defaults() {
    let p = super::DeepSeekProfile::new();
    // 形态 B（usage 挂在尾内容 chunk）由默认 extract 兼容；语义仍为 Cumulative。
    assert_eq!(p.usage_semantics(), UsageSemantics::Cumulative);
    // OpenAI 兼容口径：prompt_tokens 已含缓存命中，锚点只取 input。
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
    assert_eq!(
        p.usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
}

#[test]
fn test_map_cache_fields_prompt_cache_hit_tokens() {
    let p = super::DeepSeekProfile::new();
    let raw = json!({
        "prompt_tokens": 1024,
        "prompt_cache_hit_tokens": 512,
        "prompt_cache_miss_tokens": 512,
    });
    assert_eq!(p.map_cache_fields(&raw), (512, 512));
}

#[test]
fn test_map_cache_fields_cached_tokens_alias() {
    let p = super::DeepSeekProfile::new();
    let raw = json!({
        "prompt_tokens": 1024,
        "prompt_tokens_details": { "cached_tokens": 256 },
    });
    assert_eq!(p.map_cache_fields(&raw), (256, 0));
}

#[test]
fn test_map_cache_fields_hit_fields_preferred_over_alias() {
    let p = super::DeepSeekProfile::new();
    // 新版同时提供两者；历史字段优先（设计文档以 cached_tokens 为别名）。
    let raw = json!({
        "prompt_tokens": 1024,
        "prompt_tokens_details": { "cached_tokens": 256 },
        "prompt_cache_hit_tokens": 512,
        "prompt_cache_miss_tokens": 512,
    });
    assert_eq!(p.map_cache_fields(&raw), (512, 512));
}

#[test]
fn test_map_cache_fields_missing_fields_fill_zero() {
    let p = super::DeepSeekProfile::new();
    let raw = json!({ "prompt_tokens": 1024, "completion_tokens": 64 });
    assert_eq!(p.map_cache_fields(&raw), (0, 0));
}
