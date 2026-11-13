//! 火山方舟（Volcano Ark / Doubao）Profile。
//!
//! ⚠️ 未实测：依据调研文档实现，行为异常时以实测修正为准
//! （`docs/learn/llm-usage-reporting-vendors.md` §2）。
//!
//! 与 OpenAI 默认行为的唯一差异在请求侧 usage 参数（D9）：
//! 固定使用 `chunk_include_usage`（Ark 专属扩展），开启后**每个**数据块
//! 都携带"截至当前时刻的累计" usage，客户端只保留最新值即为最终用量。
//!
//! 因此：
//! - `usage_semantics` 保持 `Cumulative`：逐块差分、最终收敛于末块快照，
//!   天然适配累计快照流，**不得**误用 `Delta`（调研文档"勿逐块相加"）；
//! - `extract_chunk_usage` 无需重写：默认实现逐块提取、次数不限，已覆盖
//!   "每个 chunk 均挂 usage"的流（D8）；
//! - 其余扩展点同默认。

use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};

/// 火山方舟 Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct ArkProfile;

impl ArkProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for ArkProfile {
    /// Ark 专属累计模式：请求带 `chunk_include_usage = true`（D9）。
    fn usage_request_options(&self) -> UsageRequestOptions {
        UsageRequestOptions::ChunkIncludeUsage
    }
}

#[cfg(test)]
#[path = "ark_tests.rs"]
mod tests;
