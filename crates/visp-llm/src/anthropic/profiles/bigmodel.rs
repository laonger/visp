//! 智谱 GLM（BigModel / Z.AI）Profile。
//!
//! 端点：国内 `https://open.bigmodel.cn/api/anthropic`，完整路径
//! `/api/anthropic/v1/messages`（实测 401，路由存在）；海外为
//! `https://api.z.ai/api/anthropic`，同形态。
//!
//! 缓存标记：暂按官方语义使用 `InMessages`（system 尾条 + tools 最后一个）。
//! ⚠️ **生效性未实证**——官方未公开 anthropic wire 的 usage/缓存字段文档；
//! 实测若消息体内标记被忽略，只需把本文件的策略改为 `TopLevelOnly`
//! （一行变更），无需改动基类。
//!
//! 调研依据：`docs/learn/anthropic-compat-vendors.md` §7。

use crate::anthropic::profile::{AnthropicCompatProfile, CacheMarkerStrategy};

/// 智谱 GLM Profile。
#[derive(Debug, Default, Clone, Copy)]
pub struct BigModelProfile;

impl BigModelProfile {
    pub fn new() -> Self {
        Self
    }
}

impl AnthropicCompatProfile for BigModelProfile {
    fn default_base_url(&self) -> Option<&'static str> {
        Some("https://open.bigmodel.cn/api/anthropic")
    }

    fn cache_marker_strategy(&self) -> CacheMarkerStrategy {
        CacheMarkerStrategy::InMessages
    }
}
