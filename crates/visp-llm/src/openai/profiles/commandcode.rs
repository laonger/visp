//! CommandCode 网关 Profile（`https://api.commandcode.ai/provider/`）。
//!
//! 实测（docs/design/2026-11-17-visp-design-openai-stream-usage-termination-fix.md）：
//! usage 位于 finish_reason 帧之后的独立 `choices: []` 帧，基类流状态机
//! 现已等待流尾（[DONE] / EOF / drain 超时）再收尾，无需厂商特化参数，
//! 请求/解析/累加语义均与 OpenAI 官方一致。
//!
//! 独立类型保留语义占位，便于后续按需覆盖扩展点而无需改动调用方
//! （参照 [`super::openai_official::OpenAiOfficialProfile`] 的独立类型定位）。

use crate::openai::profile::OpenAiCompatProfile;

/// CommandCode 网关 Profile（= 全部默认扩展点）。
#[derive(Debug, Default, Clone, Copy)]
pub struct CommandCodeProfile;

impl CommandCodeProfile {
    pub fn new() -> Self {
        Self
    }
}

impl OpenAiCompatProfile for CommandCodeProfile {}
