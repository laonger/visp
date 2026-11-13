//! `factory.rs` 单元测试：protocol 字符串解析到正确的 provider 类型。

use std::any::Any;
use std::sync::Arc;

use visp_config::LlmModelConfig;
use visp_core::provider::LlmProvider;

use crate::aliyun::AliyunProvider;
use crate::anthropic::AnthropicProvider;
use crate::bigmodel::BigModelProvider;
use crate::factory::create_llm_provider;
use crate::openai::OpenAiProvider;
use crate::opencode::OpencodeProvider;
use crate::opencode_go::OpencodeGoProvider;

/// 需要显式 base_url 的 protocol（云厂商测试端点 / 用户自配网关）。
fn needs_base_url(protocol: &str) -> bool {
    matches!(protocol, "aliyun" | "ark" | "deepseek" | "kimi" | "generic")
}

fn config(protocol: &str) -> LlmModelConfig {
    LlmModelConfig {
        name: "test".to_string(),
        protocol: protocol.to_string(),
        provider: None,
        model: "test-model".to_string(),
        api_key: Some("test-key".to_string()),
        base_url: needs_base_url(protocol).then(|| "https://example.invalid".to_string()),
        temperature: None,
        max_tokens: None,
        max_context_tokens: None,
        thinking_budget_tokens: None,
        use_tool: None,
        image_generation: None,
        extra: Default::default(),
    }
}

fn is_type<T: 'static>(provider: &Arc<dyn LlmProvider>) -> bool {
    let any: &dyn Any = &**provider;
    any.is::<T>()
}

#[test]
fn openai_resolves_to_openai_provider() {
    let provider = create_llm_provider(&config("openai")).expect("openai provider");
    assert!(is_type::<OpenAiProvider>(&provider));
}

#[test]
fn bigmodel_resolves_to_bigmodel_provider() {
    let provider = create_llm_provider(&config("bigmodel")).expect("bigmodel provider");
    assert!(is_type::<BigModelProvider>(&provider));
}

#[test]
fn opencode_resolves_to_opencode_provider() {
    let provider = create_llm_provider(&config("opencode")).expect("opencode provider");
    assert!(is_type::<OpencodeProvider>(&provider));
}

#[test]
fn opencode_go_resolves_to_opencode_go_provider() {
    let provider = create_llm_provider(&config("opencode-go")).expect("opencode-go provider");
    assert!(is_type::<OpencodeGoProvider>(&provider));
}

#[test]
fn aliyun_resolves_to_aliyun_provider() {
    let provider = create_llm_provider(&config("aliyun")).expect("aliyun provider");
    assert!(is_type::<AliyunProvider>(&provider));
}

#[test]
fn anthropic_resolves_to_anthropic_provider() {
    let provider = create_llm_provider(&config("anthropic")).expect("anthropic provider");
    assert!(is_type::<AnthropicProvider>(&provider));
}

#[test]
fn ark_resolves_to_generic_openai_provider() {
    // 正式 Ark Profile 落地前，工厂暂映射到 GenericProfile 基类。
    let provider = create_llm_provider(&config("ark")).expect("ark provider");
    assert!(is_type::<OpenAiProvider>(&provider));
}

#[test]
fn deepseek_resolves_to_generic_openai_provider() {
    let provider = create_llm_provider(&config("deepseek")).expect("deepseek provider");
    assert!(is_type::<OpenAiProvider>(&provider));
}

#[test]
fn kimi_resolves_to_generic_openai_provider() {
    let provider = create_llm_provider(&config("kimi")).expect("kimi provider");
    assert!(is_type::<OpenAiProvider>(&provider));
}

#[test]
fn generic_resolves_to_generic_openai_provider() {
    let provider = create_llm_provider(&config("generic")).expect("generic provider");
    assert!(is_type::<OpenAiProvider>(&provider));
}

#[test]
fn unknown_protocol_returns_error() {
    let err = match create_llm_provider(&config("bogus")) {
        Ok(_) => panic!("expected unknown protocol to fail"),
        Err(err) => err,
    };
    assert!(
        err.contains("unsupported protocol 'bogus'"),
        "unexpected error: {err}"
    );
}
