//! DeepSeek Profile。
//!
//! ⚠️ 未实测：依据调研文档实现，行为异常时以实测修正为准。
//!
//! DeepSeek 与 OpenAI 默认行为的唯一差异在缓存字段：
//! - 历史字段 `prompt_cache_hit_tokens` → cache_read；
//! - 历史字段 `prompt_cache_miss_tokens` → cache_creation；
//! - 二者缺失时回退默认别名（`prompt_tokens_details.cached_tokens` /
//!   `cache_read_input_tokens` / `cache_creation_input_tokens`）。
//!
//! 流式形态（usage 挂在最后一个内容 chunk 而非独立 `choices: []` 块）
//! 已被 trait 的默认 `extract_chunk_usage` 兼容，无需重写。

use serde_json::Value;

use crate::openai::profile::OpenAiCompatProfile;

/// DeepSeek Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct DeepSeekProfile;

impl DeepSeekProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for DeepSeekProfile {
    fn map_cache_fields(&self, raw_usage: &Value) -> (u64, u64) {
        let hit = raw_usage
            .get("prompt_cache_hit_tokens")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);
        let miss = raw_usage
            .get("prompt_cache_miss_tokens")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);

        // 默认别名：prompt_tokens_details.cached_tokens，其次
        // cache_read_input_tokens（部分 OpenAI 兼容网关使用）。
        let alias_read = raw_usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .or_else(|| {
                raw_usage
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0)
            });

        let cache_read = hit.or(alias_read).unwrap_or(0);
        let cache_creation = miss
            .or_else(|| {
                raw_usage
                    .get("cache_creation_input_tokens")
                    .and_then(Value::as_u64)
            })
            .unwrap_or(0);

        (cache_read, cache_creation)
    }
}

#[cfg(test)]
#[path = "deepseek_tests.rs"]
mod tests;
