//! 与厂商无关的 usage 归一化与累加。
//!
//! 设计依据：`docs/design/2026-11-13-visp-design-openai-compat-profiles.md`
//! 扩展点 2/3、D2/D5/D6/D7/D10。
//!
//! - 提取阶段（Profile 的 `extract_chunk_usage`）只取数、不解释语义，
//!   产出 [`RawUsage`]；
//! - 解释阶段（本模块 [`UsageAccumulator`]）按 [`UsageSemantics`] 差分或直加；
//! - cache 两字段在提取阶段恒为 0，由扩展点 4 统一填写（D7），
//!   `input_tokens` 始终保持厂商原始总量，不叠加 cache（B1）。
//!   占用账本锚点如何从 usage 字段换算（是否把 cache 与 input 相加）由
//!   [`visp_core::provider::CacheSemantics`] 在 core 侧分支处理，不改变原始口径。

use serde_json::Value;

/// 流式 usage 的累加语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSemantics {
    /// 每个 chunk 的 usage 是从请求开始累计的总量（OpenAI 规范），逐 chunk 差分。
    Cumulative,
    /// 每个 chunk 的 usage 是该 chunk 自身的增量，直接累加。
    Delta,
}

/// 单个 chunk 提取出的原始用量（尚未解释语义）。
///
/// 字段缺失一律填 0（D6，B 方案）；`raw_usage` 原样保留厂商 usage 对象，
/// 供扩展点 4 映射 cache 字段与排障日志使用。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// 提取阶段恒为 0，由扩展点 4 从 `raw_usage` 统一填写（D7）。
    pub cache_read_input_tokens: u64,
    /// 提取阶段恒为 0，由扩展点 4 从 `raw_usage` 统一填写（D7）。
    pub cache_creation_input_tokens: u64,
    /// cost 是流末尾单值；缺失为 `None`，累加器取最后一次非 `None` 覆盖（D10）。
    pub cost: Option<f64>,
    /// 厂商 usage 对象原始 JSON；无 usage 时为 `Value::Null`。
    pub raw_usage: Value,
}

impl RawUsage {
    /// 构造一个除 `raw_usage` 外全零的 RawUsage（D6）。
    pub fn with_raw_usage(raw_usage: Value) -> Self {
        Self {
            raw_usage,
            ..Self::default()
        }
    }
}

/// 单个 chunk 解释后的增量（供 `ChatEvent::UsageDelta` 实时上报）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageDelta {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

impl UsageDelta {
    pub fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_creation_input_tokens == 0
            && self.cache_read_input_tokens == 0
    }
}

/// 累加后的 usage 总量。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

/// usage 累加器。
///
/// - [`UsageSemantics::Cumulative`]：保存相邻两次 seen 总量，逐块差分。
///   中间块缺 usage（全 0）时 seen 不回退，下一块差值即期间消耗；
///   最终总量收敛于末块快照。
/// - [`UsageSemantics::Delta`]：每块直接累加。
/// - cost 两种语义下均取最后一次非 `None` 值覆盖，不做差分。
pub struct UsageAccumulator {
    semantics: UsageSemantics,
    /// Cumulative 语义下最近一次 seen 的总量。
    seen: UsageTotals,
    totals: UsageTotals,
    cost: Option<f64>,
}

impl UsageAccumulator {
    pub fn new(semantics: UsageSemantics) -> Self {
        Self {
            semantics,
            seen: UsageTotals::default(),
            totals: UsageTotals::default(),
            cost: None,
        }
    }

    pub fn semantics(&self) -> UsageSemantics {
        self.semantics
    }

    /// 消费一个提取出的原始用量，返回本块增量；无增量时返回 `None`。
    pub fn push(&mut self, raw: &RawUsage) -> Option<UsageDelta> {
        let delta = match self.semantics {
            UsageSemantics::Cumulative => {
                let delta = UsageDelta {
                    input_tokens: raw.input_tokens.saturating_sub(self.seen.input_tokens),
                    output_tokens: raw.output_tokens.saturating_sub(self.seen.output_tokens),
                    cache_creation_input_tokens: raw
                        .cache_creation_input_tokens
                        .saturating_sub(self.seen.cache_creation_input_tokens),
                    cache_read_input_tokens: raw
                        .cache_read_input_tokens
                        .saturating_sub(self.seen.cache_read_input_tokens),
                };
                // 只为非 0 字段推进 seen：兼容 running-total 流中夹带的
                // 零值/缺字段块，避免 next 块重复差分。
                if raw.input_tokens > 0 {
                    self.seen.input_tokens = raw.input_tokens;
                }
                if raw.output_tokens > 0 {
                    self.seen.output_tokens = raw.output_tokens;
                }
                if raw.cache_creation_input_tokens > 0 {
                    self.seen.cache_creation_input_tokens = raw.cache_creation_input_tokens;
                }
                if raw.cache_read_input_tokens > 0 {
                    self.seen.cache_read_input_tokens = raw.cache_read_input_tokens;
                }
                delta
            }
            UsageSemantics::Delta => UsageDelta {
                input_tokens: raw.input_tokens,
                output_tokens: raw.output_tokens,
                cache_creation_input_tokens: raw.cache_creation_input_tokens,
                cache_read_input_tokens: raw.cache_read_input_tokens,
            },
        };

        self.totals.input_tokens = self.totals.input_tokens.saturating_add(delta.input_tokens);
        self.totals.output_tokens = self
            .totals
            .output_tokens
            .saturating_add(delta.output_tokens);
        self.totals.cache_creation_input_tokens = self
            .totals
            .cache_creation_input_tokens
            .saturating_add(delta.cache_creation_input_tokens);
        self.totals.cache_read_input_tokens = self
            .totals
            .cache_read_input_tokens
            .saturating_add(delta.cache_read_input_tokens);

        if let Some(c) = raw.cost {
            self.cost = Some(c);
        }

        if delta.is_zero() { None } else { Some(delta) }
    }

    /// 当前累计总量（`input_tokens` 为厂商原始总量，不含 cache，B1）。
    pub fn totals(&self) -> UsageTotals {
        self.totals
    }

    /// 最后一次非 `None` 的 cost。
    pub fn cost(&self) -> Option<f64> {
        self.cost
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
