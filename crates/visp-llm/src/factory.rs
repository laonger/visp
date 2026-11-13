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
//! 厂商差异由各 Profile 文件按调研文档落地）；除 `generic` 外均依据
//! 调研文档、**未实测**，行为异常时以实测修正为准。`aliyun` 因原生
//! 文生图端点保留独立薄包装 provider。

use std::sync::Arc;

use visp_config::LlmModelConfig;
use visp_core::provider::LlmProvider;

use crate::aliyun::AliyunProvider;
use crate::anthropic::AnthropicProvider;
use crate::bigmodel::BigModelProvider;
use crate::openai::OpenAiProvider;
use crate::openai::profile::OpenAiCompatProfile;
use crate::openai::profiles::{
    ArkProfile, DeepSeekProfile, GenericProfile, KimiProfile, OpenAiOfficialProfile,
};
use crate::opencode::OpencodeProvider;
use crate::opencode_go::OpencodeGoProvider;

type ProviderBuilder = fn(&LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String>;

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
    ("generic", build_generic_vendor),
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
    builder(config)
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

fn build_openai(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "OPENAI_API_KEY")?;
    let provider = match &config.base_url {
        Some(base_url) => OpenAiProvider::with_base_url(
            api_key,
            base_url.clone(),
            Box::new(OpenAiOfficialProfile),
        ),
        None => OpenAiProvider::new(api_key, Box::new(OpenAiOfficialProfile)),
    };
    Ok(Arc::new(
        provider.with_provider_metadata(&config.protocol, config.provider.clone()),
    ))
}

fn build_bigmodel(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "BIGMODEL_API_KEY")?;
    Ok(Arc::new(
        BigModelProvider::new(api_key, config.base_url.clone())
            .with_provider_metadata(&config.protocol, config.provider.clone()),
    ))
}

fn build_opencode(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "OPENCODE_API_KEY")?;
    if let Some(base_url) = &config.base_url {
        Ok(Arc::new(
            OpencodeProvider::new(api_key, Some(base_url.clone()))
                .with_provider_metadata(&config.protocol, config.provider.clone()),
        ))
    } else if config.protocol == "opencode-go" {
        // "opencode-go" 默认指向 Go 通道 v1 端点
        Ok(Arc::new(
            OpencodeGoProvider::new(api_key, None)
                .with_provider_metadata(&config.protocol, config.provider.clone()),
        ))
    } else {
        Ok(Arc::new(
            OpencodeProvider::new(api_key, None)
                .with_provider_metadata(&config.protocol, config.provider.clone()),
        ))
    }
}

fn build_aliyun(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "ALIYUN_API_KEY")?;
    let base_url = config
        .base_url
        .clone()
        .ok_or_else(|| "ALIYUN base_url not set (configure base_url in daemon.toml)".to_string())?;
    Ok(Arc::new(
        AliyunProvider::new(api_key, base_url)
            .with_provider_metadata(&config.protocol, config.provider.clone()),
    ))
}

fn build_anthropic(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    let api_key = require_api_key(config, "ANTHROPIC_API_KEY")?;
    let provider = match &config.base_url {
        Some(base_url) => AnthropicProvider::with_base_url(api_key, base_url.clone()),
        None => AnthropicProvider::new(api_key),
    };
    Ok(Arc::new(provider))
}

/// `ark` / `deepseek` / `kimi` / `generic` 的构造：各自 Profile。
fn build_vendor_with_profile(
    config: &LlmModelConfig,
    profile: Box<dyn OpenAiCompatProfile>,
) -> Result<Arc<dyn LlmProvider>, String> {
    let env_var = format!("{}_API_KEY", config.protocol.to_uppercase());
    let api_key = require_api_key(config, &env_var)?;
    let base_url = require_base_url(config)?;
    Ok(Arc::new(
        OpenAiProvider::with_base_url(api_key, base_url, profile)
            .with_provider_metadata(&config.protocol, config.provider.clone()),
    ))
}

fn build_ark(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, Box::new(ArkProfile))
}

fn build_deepseek(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, Box::new(DeepSeekProfile))
}

fn build_kimi(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, Box::new(KimiProfile))
}

fn build_generic_vendor(config: &LlmModelConfig) -> Result<Arc<dyn LlmProvider>, String> {
    build_vendor_with_profile(config, Box::new(GenericProfile))
}

#[cfg(test)]
#[path = "factory_tests.rs"]
mod tests;
