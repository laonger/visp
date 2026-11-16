//! `protocol` → [`LlmProvider`] 的唯一工厂。
//!
//! 设计依据：`docs/design/2026-11-13-visp-design-openai-compat-profiles.md`
//! §3.4。daemon 原先在 `main.rs` 与 `service.rs` 各有一份重复实现，现统一
//! 收敛到这里。
//!
//! 注册表项为 `protocol → fn(&LlmModelConfig) -> Arc<dyn LlmProvider>`：
//! 工厂对具体子类的 config 需求零知识，新增厂商只需注册一行。
//!
//! `ark` / `deepseek` / `kimi` 已注册各自 Profile（脚手架为全默认，
//! 厂商差异由各 Profile 文件按调研文档落地）；均依据调研文档、
//! **未实测**，行为异常时以实测修正为准。`aliyun` 因原生
//! 文生图端点保留独立薄包装 provider。

use std::sync::Arc;

use visp_config::{LlmModelConfig, Wire, default_wire};
use visp_core::provider::LlmProvider;

use crate::aliyun::AliyunProvider;
use crate::anthropic::AnthropicProvider;
use crate::anthropic::profile::AnthropicCompatProfile;
use crate::anthropic::profiles as anthropic_profiles;
use crate::anthropic::profiles::OfficialProfile;
use crate::bigmodel::BigModelProvider;
use crate::openai::OpenAiProvider;
use crate::openai::profile::OpenAiCompatProfile;
use crate::openai::profiles::{
    ArkProfile, CommandCodeProfile, DeepSeekProfile, KimiProfile,
    OpenAiOfficialProfile,
};
use crate::opencode::OpencodeProvider;
use crate::opencode_go::OpencodeGoProvider;

type ProviderBuilder = fn(&LlmModelConfig, Wire) -> Result<Arc<dyn LlmProvider>, String>;

/// protocol 字符串 → 构造器。顺序即错误信息中支持列表的顺序。
const REGISTRY: &[(&str, ProviderBuilder)] = &[
    ("openai", build_openai),
    ("bigmodel", build_bigmodel),
    ("opencode", build_opencode),
    ("opencode-go", build_opencode),
    ("aliyun", build_aliyun),
    ("anthropic", build_anthropic),
    ("ark", build_ark),
    ("deepseek", build_deepseek),
    ("kimi", build_kimi),
    // CommandCode 网关：usage 在 finish 帧之后的独立帧（基类状态机已等待流尾）
    ("commandcode", build_commandcode),
];

/// 根据模型配置创建 provider。
///
/// 未知 protocol 返回明确错误（不再回退到 anthropic）。
pub fn create_llm_provider(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let builder = REGISTRY
        .iter()
        .find(|(protocol, _)| *protocol == config.protocol.as_str())
        .map(|(_, builder)| *builder)
        .ok_or_else(|| {
            let supported = REGISTRY
                .iter()
                .map(|(protocol, _)| *protocol)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "unsupported protocol '{}' (supported: {supported})",
                config.protocol
            )
        })?;
    // wire 为构造期属性：显式配置优先，否则取 protocol 的默认 wire。
    let wire = config
        .wire
        .unwrap_or_else(|| default_wire(&config.protocol));
    match wire {
        // vendor + anthropic wire 同样走 Anthropic 报文；base_url 由 Profile
        // 默认端点兜底，无默认端点的 vendor（provider = "generic"）仍需显式配置。
        Wire::Anthropic => build_anthropic_with_wire(config),
        Wire::OpenAi => builder(config, wire),
    }
}

fn require_api_key(config: &LlmModelConfig, env_var: &str) -> Result<String, String> {
    config
        .api_key
        .clone()
        .ok_or_else(|| format!("{env_var} not set (configure api_key or set env)"))
}

fn require_base_url(config: &LlmModelConfig) -> Result<String, String> {
    config.base_url.clone().ok_or_else(|| {
        format!(
            "{} base_url not set (configure base_url in daemon.toml)",
            config.protocol.to_uppercase()
        )
    })
}

fn build_openai(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "OPENAI_API_KEY")?;
    let provider = match &config.base_url {
        Some(base_url) => OpenAiProvider::with_base_url(
            api_key,
            base_url.clone(),
            Box::new(OpenAiOfficialProfile),
        ),
        None => OpenAiProvider::new(api_key, Box::new(OpenAiOfficialProfile)),
    };
    Ok(Arc::new(provider.with_provider_metadata(
        &config.protocol,
        config.provider.clone(),
        wire.as_str(),
    )))
}

fn build_bigmodel(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "BIGMODEL_API_KEY")?;
    Ok(Arc::new(
        BigModelProvider::new(api_key, config.base_url.clone()).with_provider_metadata(
            &config.protocol,
            config.provider.clone(),
            wire.as_str(),
        ),
    ))
}

fn build_opencode(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "OPENCODE_API_KEY")?;
    if let Some(base_url) = &config.base_url {
        Ok(Arc::new(
            OpencodeProvider::new(api_key, Some(base_url.clone())).with_provider_metadata(
                &config.protocol,
                config.provider.clone(),
                wire.as_str(),
            ),
        ))
    } else if config.protocol == "opencode-go" {
        // "opencode-go" 默认指向 Go 通道 v1 端点
        Ok(Arc::new(
            OpencodeGoProvider::new(api_key, None).with_provider_metadata(
                &config.protocol,
                config.provider.clone(),
                wire.as_str(),
            ),
        ))
    } else {
        Ok(Arc::new(
            OpencodeProvider::new(api_key, None).with_provider_metadata(
                &config.protocol,
                config.provider.clone(),
                wire.as_str(),
            ),
        ))
    }
}

fn build_aliyun(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "ALIYUN_API_KEY")?;
    let base_url = config
        .base_url
        .clone()
        .ok_or_else(|| "ALIYUN base_url not set (configure base_url in daemon.toml)".to_string())?;
    Ok(Arc::new(
        AliyunProvider::new(api_key, base_url).with_provider_metadata(
            &config.protocol,
            config.provider.clone(),
            wire.as_str(),
        ),
    ))
}

fn build_anthropic(config: &LlmModelConfig, _wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    build_anthropic_with_wire(config)
}

/// 由 vendor 选择 Anthropic Profile。
///
/// `config.provider` 命中已知厂商时优先；否则按 `config.protocol` 分发
/// （存量配置通常只写 protocol）。`anthropic` 自身 → [`OfficialProfile`]；
/// 未知 protocol → 报错不回退（矩阵-工厂一致性保证：WIRE_MATRIX 新增
/// anthropic 条目而漏写 Profile 分支时显式暴露，而非静默套用 official 行为）。
fn anthropic_profile(config: &LlmModelConfig) -> Result<Box<dyn AnthropicCompatProfile>, String> {
    let explicit_provider = config.provider.as_deref().map(str::to_ascii_lowercase);
    let vendor = match explicit_provider.as_deref() {
        Some(vendor @ ("ark" | "bigmodel" | "deepseek" | "kimi" | "opencode" | "generic")) => {
            vendor.to_string()
        }
        _ => config.protocol.to_ascii_lowercase(),
    };
    Ok(match vendor.as_str() {
        "ark" => Box::new(anthropic_profiles::ArkProfile::new()),
        "bigmodel" => Box::new(anthropic_profiles::BigModelProfile::new()),
        "deepseek" => Box::new(anthropic_profiles::DeepSeekProfile::new()),
        "kimi" => Box::new(anthropic_profiles::KimiProfile::new()),
        "opencode" => Box::new(anthropic_profiles::OpencodeProfile::new()),
        "generic" => Box::new(anthropic_profiles::GenericProfile::new()),
        "anthropic" => Box::new(OfficialProfile::new()),
        _ => {
            return Err(format!(
                "no Anthropic Profile branch for protocol '{vendor}' \
                 (WIRE_MATRIX declares anthropic wire but factory.rs lacks a profile)"
            ));
        }
    })
}

/// Anthropic Messages 报文构造路径。
///
/// base_url 三级解析：显式 `config.base_url` → Profile `default_base_url()`
/// → 报错（仅 `generic` 等无默认端点的 vendor 会走到第三级）。
fn build_anthropic_with_wire(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "ANTHROPIC_API_KEY")?;
    let profile = anthropic_profile(config)?;
    let base_url = config
        .base_url
        .clone()
        .or_else(|| profile.default_base_url().map(str::to_string))
        .ok_or_else(|| {
            format!(
                "generic wire requires explicit base_url for protocol '{}' \
                 (configure base_url in daemon.toml)",
                config.protocol
            )
        })?;
    let provider = AnthropicProvider::with_base_url(api_key, base_url, profile);
    Ok(Arc::new(provider.with_provider_metadata(
        &config.protocol,
        config.provider.clone(),
        "anthropic",
    )))
}

/// `ark` / `deepseek` / `kimi` 的构造：各自 Profile。
fn build_vendor_with_profile(
    config: &LlmModelConfig,
    wire: Wire,
    profile: Box<dyn OpenAiCompatProfile>,
) -> Result<Arc<dyn LlmProvider>, String> {
    let env_var = format!("{}_API_KEY", config.protocol.to_uppercase());
    let api_key = require_api_key(config, &env_var)?;
    let base_url = require_base_url(config)?;
    Ok(Arc::new(
        OpenAiProvider::with_base_url(api_key, base_url, profile).with_provider_metadata(
            &config.protocol,
            config.provider.clone(),
            wire.as_str(),
        ),
    ))
}

fn build_ark(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, wire, Box::new(ArkProfile))
}

fn build_deepseek(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, wire, Box::new(DeepSeekProfile))
}

fn build_kimi(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, wire, Box::new(KimiProfile))
}

fn build_commandcode(config: &LlmModelConfig, wire: Wire) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, wire, Box::new(CommandCodeProfile))
}

#[cfg(test)]
#[path = "factory_tests.rs"]
mod tests;
