//! BigModel（智谱 AI / GLM）Profile。
//!
//! 智谱 bigmodel 的 API 是 OpenAI 兼容的（base_url 指向
//! https://open.bigmodel.cn/api/paas/v4），复用 `OpenAiProvider` 的完整实现
//! （SSE 解析、reasoning_content、tool_calls、finish_reason 容错）。
//!
//! 厂商差异（设计文档 §3.3、计划步骤 3e）：
//! - `usage_request_options = None`：GLM 流式 usage 无需 opt-in 必定上报
//!   （挂在带 `finish_reason` 的尾 chunk 上），且严格网关对多余参数可能 400；
//! - temperature 范围 [0.0, 1.0]（OpenAI 是 0~2）：在请求体构建末尾
//!   `adjust_request_body()` 中 clamp（D15），不再包装 `chat_stream` 克隆
//!   config 做修正。
//!
//! usage 提取沿用默认实现：默认 `extract_chunk_usage` 已兼容 GLM 的形态 B
//! （尾内容 chunk 挂 usage），并原样填充 `raw_usage`；cache 字段由
//! `map_cache_fields` 从 `prompt_tokens_details.cached_tokens` 映射。
//!
//! Provider 由工厂直接构造 `OpenAiProvider` + 本 Profile，不再保留薄包装文件。

use serde_json::Value;

use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};

/// 智谱 bigmodel 默认 base_url。
pub const DEFAULT_BASE_URL: &str = "https://open.bigmodel.cn/api/paas/v4";

/// 智谱 temperature 范围 [0.0, 1.0]（OpenAI 是 0~2），clamp 到合法范围。
fn clamp_temperature(t: f64) -> f64 {
    t.clamp(0.0, 1.0)
}

/// 智谱 GLM Profile：只声明与 OpenAI 官方默认行为的差异。
#[derive(Debug, Default, Clone, Copy)]
pub struct BigModelProfile;

impl BigModelProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for BigModelProfile {
    fn usage_request_options(&self) -> UsageRequestOptions {
        // GLM 无需 stream_options 也会在尾 chunk 上报 usage；
        // 不携带以避免严格网关 400（D9）。
        UsageRequestOptions::None
    }

    fn adjust_request_body(&self, body: &mut Value) {
        // 厂商强制修正（D15）：在 extra 透传完成后作用于构建好的 body。
        if let Some(temperature) = body.get("temperature").and_then(Value::as_f64) {
            body["temperature"] = serde_json::json!(clamp_temperature(temperature));
        }
    }
}

#[cfg(test)]
#[path = "bigmodel_tests.rs"]
mod tests;
