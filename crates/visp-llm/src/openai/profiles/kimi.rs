//! Kimi（Moonshot）Profile。
//!
//! ⚠️ 未实测：依据调研文档实现，行为异常时以实测修正为准。
//!
//! Kimi 与 OpenAI 默认行为的唯一差异在缓存字段（调研文档 §8）：
//! - `prompt_tokens_details.cached_tokens` → cache_read（与默认一致）；
//! - `prompt_tokens_details.cache_write_tokens` → cache_creation
//!   （OpenAI 默认不映射写入缓存）；
//! - 缺失时回退默认别名 `cache_read_input_tokens` /
//!   `cache_creation_input_tokens`。
//!
//! 口径：`prompt_tokens` 为总输入（缓读 + 缓写 + 未缓存，三者互斥且
//! 之和等于它），故 `input_tokens` 保持原值，不叠加 cache（B1）。
//!
//! 流式形态为标准 OpenAI：`choices: []` 独立用量块，明细仅在最后
//! usage chunk 完整出现；由 trait 默认 `extract_chunk_usage` 与
//! `Cumulative` 语义直接兼容，无需重写。

use serde_json::Value;

use crate::openai::profile::OpenAiCompatProfile;

/// Kimi Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct KimiProfile;

impl KimiProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for KimiProfile {
    fn map_cache_fields(&self, raw_usage: &Value) -> (u64, u64) {
        let details = raw_usage.get("prompt_tokens_details");

        let cache_read = details
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .or_else(|| {
                raw_usage
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0)
            })
            .unwrap_or(0);

        let cache_creation = details
            .and_then(|d| d.get("cache_write_tokens"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .or_else(|| {
                raw_usage
                    .get("cache_creation_input_tokens")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0)
            })
            .unwrap_or(0);

        (cache_read, cache_creation)
    }
}

#[cfg(test)]
#[path = "kimi_tests.rs"]
mod tests;
