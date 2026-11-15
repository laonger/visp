//! Anthropic 兼容 Provider 的厂商差异扩展点。
//!
//! 设计依据：`docs/design/2026-11-15-visp-design-anthropic-compat-profiles.md`
//! §3、§4.2。
//!
//! 基类（`AnthropicProvider`）持有 `Arc<dyn AnthropicCompatProfile>`，在请求
//! 构建阶段调用本 trait 的扩展点。所有方法都有默认实现，**默认行为 =
//! Anthropic 官方行为**；子类只声明与默认值的差异。
//!
//! 与 OpenAI 侧的分工差异：anthropic wire 的流式 usage 形态在支持者之间
//! 高度一致（`message_start` 快照 + `message_delta` 覆盖，累计口径），
//! 故不设提取/累加扩展点，作为基类固定逻辑。

use visp_config::LlmConfig;

/// 请求侧缓存标记（`cache_control`）的注入位置。
///
/// 标记取值统一为官方协议形态 `{"type":"ephemeral"}`；策略只决定位置，
/// 不决定取值（设计 §4.2 扩展点 2）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CacheMarkerStrategy {
    /// system 尾条 + tools 最后一个定义注入 `cache_control`
    /// （官方协议、Ark、bigmodel、opencode、generic）。
    #[default]
    InMessages,
    /// 仅在请求体顶层注入 `cache_control`（Kimi：消息体内的标记被忽略）。
    TopLevelOnly,
    /// 不注入任何缓存标记（DeepSeek：缓存全自动，标记被忽略）。
    None,
}

/// 头名 → 头值。由基类在构建请求时应用（可含 per-session 值）。
pub type ExtraHeaders = Vec<(String, String)>;

/// Anthropic 兼容 Provider 的厂商差异扩展点。
///
/// 全部方法带默认实现，默认即 Anthropic 官方行为；子类（Profile）按需覆盖。
///
/// 继承 [`std::any::Any`] 以便测试对工厂挂载的 Profile 做 `TypeId` 校验。
pub trait AnthropicCompatProfile: Send + Sync + std::any::Any {
    /// 厂商默认端点；`None` = 必须显式配置（generic）。
    ///
    /// 优先级：`config.base_url` 优先 → Profile 默认 → 均无则报必填错。
    fn default_base_url(&self) -> Option<&'static str> {
        None
    }

    /// 缓存标记注入策略，默认 `InMessages`（官方语义）。
    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::InMessages
    }

    /// 厂商请求体强制修正，默认恒等（本期无已知用例，预留）。
    ///
    /// 在请求体构建完成后调用；键冲突时厂商赢。
    fn adjust_request_body(&self, _body: &mut serde_json::Value) {}

    /// 构建每个请求时的额外头（唯一接收 per-session 配置的方法）。默认空。
    fn extra_headers(&self, _config: &LlmConfig) -> ExtraHeaders {
        Vec::new()
    }
}
