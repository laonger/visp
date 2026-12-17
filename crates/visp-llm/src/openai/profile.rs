//! OpenAI 兼容 Provider 的厂商差异扩展点。
//!
//! 设计依据：`docs/design/2026-11-13-visp-design-openai-compat-profiles.md`
//! §3.2、D6–D11/D13/D15。
//!
//! 基类（`OpenAiProvider`）持有 `Box<dyn OpenAiCompatProfile>`，在请求构建、
//! SSE 解析、usage 管线中调用本 trait 的扩展点。所有方法都有默认实现，
//! **默认行为 = OpenAI 官方行为**；子类只声明与默认值的差异。
//!
//! 分工约定：
//! - 提取阶段（扩展点 2）只取数、不解释语义，cache 两字段恒为 0（D7）；
//! - 解释阶段（扩展点 3/4）由基类调用 [`usage::UsageAccumulator`] 与
//!   [`OpenAiCompatProfile::map_cache_fields`] 完成；
//! - Profile 方法不接触构造期配置（D11）；唯一例外是
//!   [`OpenAiCompatProfile::extra_headers`]，它在构建每个请求时接收
//!   per-session 的 [`LlmConfig`]。

use serde_json::Value;
use visp_config::LlmConfig;
use visp_core::provider::CacheSemantics;

use super::usage::{RawUsage, UsageSemantics};
use crate::openai::ReasoningEchoPolicy;

/// usage 请求参数的三种形态（纯"请求参数"语义，D9）。
///
/// 只描述"请求里发什么 usage 参数"，不暗示响应形态——响应由
/// [`OpenAiCompatProfile::extract_chunk_usage`] 自适应（D8）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UsageRequestOptions {
    /// 带 `stream_options.include_usage = true`
    /// （OpenAI/Kimi/DeepSeek/vLLM/llama.cpp）。
    #[default]
    StreamOptions,
    /// 带 `chunk_include_usage = true`（Ark 专属参数，响应变为逐 chunk
    /// 累计快照）。
    ChunkIncludeUsage,
    /// 不带任何 usage 参数（GLM、opencode zen 等，避免严格网关 400）。
    None,
}

/// 头名 → 头值。由基类在构建请求时应用（可含 per-session 值）。
pub type ExtraHeaders = Vec<(String, String)>;

/// OpenAI 兼容 Provider 的厂商差异扩展点。
///
/// 全部方法带默认实现，默认即 OpenAI 官方行为；子类（Profile）按需覆盖。
pub trait OpenAiCompatProfile: Send + Sync {
    /// 请求侧 usage 参数形态（D9）。默认 `stream_options.include_usage=true`。
    fn usage_request_options(&self) -> UsageRequestOptions {
        UsageRequestOptions::StreamOptions
    }

    /// 从单个 SSE chunk 提取原始用量（扩展点 2）。
    ///
    /// 默认实现兼容：
    /// - 形态 A：`{"choices":[],"usage":{...}}` 独立用量块；
    /// - 形态 B：尾内容 chunk 同时挂 `usage`；
    /// - opencode 的非标准帧：仅帧顶层 `cost`、无 `usage` 对象。
    ///
    /// 逐块提取、次数不限（D8）：对"每个 chunk 均挂 usage"的流同样适用，
    /// 累加语义由 [`Self::usage_semantics`] 决定。
    ///
    /// **提取阶段 cache 两字段恒为 0**（D7），由
    /// [`Self::map_cache_fields`] 统一填写；`raw_usage` 必须原样保留厂商
    /// `usage` 对象（无 usage 时为 [`Value::Null`]）。
    ///
    /// **重写者注意**：即使只提取自有字段，也必须在返回的 [`RawUsage`] 中
    /// 填入 `raw_usage`，否则 cache 映射与排障日志会丢失数据。
    fn extract_chunk_usage(&self, chunk: &Value) -> Option<RawUsage> {
        let usage = chunk.get("usage").filter(|u| !u.is_null());
        let empty_headers = reqwest::header::HeaderMap::new();
        let cost = self.extract_cost(chunk, &empty_headers);

        let Some(usage) = usage else {
            // 非标准尾帧：只有顶层 cost，没有 usage 对象。
            return cost.map(|cost| RawUsage {
                cost: Some(cost),
                ..RawUsage::default()
            });
        };

        let mut raw = map_usage_fields(usage);
        raw.cost = cost;

        // 与现状行为一致：全零 usage 且无 cost 时不发射 usage 事件。
        if raw.input_tokens == 0 && raw.output_tokens == 0 && raw.cost.is_none() {
            return None;
        }

        Some(raw)
    }

    /// usage 累加语义（扩展点 3）。默认 `Cumulative`（逐块差分）。
    fn usage_semantics(&self) -> UsageSemantics {
        UsageSemantics::Cumulative
    }

    /// usage 字段的缓存口径语义，供 core 层的占用账本锚点换算使用。
    ///
    /// 默认 [`CacheSemantics::IncludedInInput`]：OpenAI 兼容 wire 中
    /// `prompt_tokens` 已含缓存命中（`prompt_tokens_details.cached_tokens`
    /// 是其子集字段，实测恒有 cache_read ⊆ input）；锚点只取 `input`，
    /// cache 字段仅作统计，避免重复计数。
    fn cache_semantics(&self) -> CacheSemantics {
        CacheSemantics::IncludedInInput
    }

    /// 从 `raw_usage` 映射 cache 字段（扩展点 4，D7 单一来源）。
    ///
    /// 返回 `(cache_read, cache_creation)`；字段缺失填 0（D6）。
    /// 默认：`prompt_tokens_details.cached_tokens` → cache_read，
    /// 兼容 Anthropic 风格字段回退（`cache_read_input_tokens` /
    /// `cache_creation_input_tokens`，部分 OpenAI 兼容厂商使用）。
    fn map_cache_fields(&self, raw_usage: &Value) -> (u64, u64) {
        let cached = raw_usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = if cached == 0 {
            raw_usage
                .get("cache_read_input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        } else {
            cached
        };
        let cache_creation = raw_usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        (cache_read, cache_creation)
    }

    /// 提取 cost（扩展点 5，独立函数 D10）。
    ///
    /// 默认：帧顶层 `cost` 优先 → `usage.cost` → `None`，与现状
    /// `openai.rs` 一致；接受 JSON 数字或字符串数字（opencode zen 用字符串）。
    /// cost 为流末尾单值，由基类取最后一次非 `None` 值覆盖，无需差分。
    fn extract_cost(
        &self,
        chunk: &Value,
        _response_headers: &reqwest::header::HeaderMap,
    ) -> Option<f64> {
        parse_cost(chunk.get("cost")).or_else(|| {
            chunk
                .get("usage")
                .filter(|u| !u.is_null())
                .and_then(|usage| parse_cost(usage.get("cost")))
        })
    }

    /// reasoning 回传策略（扩展点 6）。默认 `Passthrough`（与现状一致）。
    fn reasoning_echo_policy(&self) -> ReasoningEchoPolicy {
        ReasoningEchoPolicy::Passthrough
    }

    /// 请求体厂商强制修正（扩展点 7，无 config 参数 D11）。
    ///
    /// 在 extra 用户参数透传后调用（D15），键冲突时厂商赢。默认恒等。
    fn adjust_request_body(&self, _body: &mut Value) {}

    /// 构建每个请求时的额外头（扩展点 8，唯一接收 per-session config 的
    /// 方法 D11）。默认空。
    fn extra_headers(&self, _config: &LlmConfig) -> ExtraHeaders {
        Vec::new()
    }

    /// Profile 默认 base_url（扩展点 9）。config.base_url 优先 →
    /// Profile 默认 → 均无则报必填错。默认 `None`（不放松必填校验）。
    fn default_base_url(&self) -> Option<&'static str> {
        None
    }

    /// 非流式响应 usage 提取（扩展点 10，D13 预留）。
    ///
    /// 默认标准映射：`prompt_tokens` / `completion_tokens` /
    /// `usage.cost`。与流式提取保持一致，cache 两字段恒为 0（D7），
    /// `raw_usage` 原样透传，后续由 `map_cache_fields` 填写 cache。
    /// 当前无非流式 chat 路径，无调用方。
    fn extract_response_usage(&self, response: &Value) -> Option<RawUsage> {
        let usage = response.get("usage").filter(|u| !u.is_null())?;
        let mut raw = map_usage_fields(usage);
        raw.cost = parse_cost(usage.get("cost"));
        Some(raw)
    }
}

/// 流式/非流式共用的字段映射（D13）：`prompt_tokens` / `completion_tokens`
/// → input/output，cache 两字段恒为 0（D7），`raw_usage` 原样透传。
fn map_usage_fields(usage: &Value) -> RawUsage {
    RawUsage {
        input_tokens: usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_input_tokens: 0,
        cache_creation_input_tokens: 0,
        cost: None,
        raw_usage: usage.clone(),
    }
}

/// 解析 cost 字段：接受 JSON 数字或字符串形式的数字（opencode zen 用字符串）。
fn parse_cost(v: Option<&Value>) -> Option<f64> {
    let parsed = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    parsed.is_finite().then_some(parsed)
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
