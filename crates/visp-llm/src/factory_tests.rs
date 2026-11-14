//! `factory.rs` 单元测试：protocol 字符串解析到正确的 provider 类型。

use std::any::Any;
use std::sync::Arc;

use visp_config::{LlmModelConfig, Wire, supported_wires};
use visp_core::provider::LlmProvider;

use crate::aliyun::AliyunProvider;
use crate::anthropic::AnthropicProvider;
use crate::bigmodel::BigModelProvider;
use crate::factory::{REGISTRY, create_llm_provider};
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
        wire: None,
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

fn with_wire(mut config: LlmModelConfig, wire: Wire) -> LlmModelConfig {
    config.wire = Some(wire);
    config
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

// --- wire 解析与基类路由 ---

#[test]
fn test_wire_resolution_default() {
    // 未写 wire：anthropic 按默认 wire 走 Anthropic 报文，其余走 OpenAI 报文。
    let anthropic = create_llm_provider(&config("anthropic")).expect("anthropic provider");
    assert!(is_type::<AnthropicProvider>(&anthropic));
    let kimi = create_llm_provider(&config("kimi")).expect("kimi provider");
    assert!(is_type::<OpenAiProvider>(&kimi));
}

#[test]
fn test_wire_resolution_explicit() {
    // kimi + anthropic wire → Anthropic Messages 报文基类。
    let anthropic_wire = create_llm_provider(&with_wire(config("kimi"), Wire::Anthropic))
        .expect("kimi with anthropic wire");
    assert!(is_type::<AnthropicProvider>(&anthropic_wire));

    // kimi + openai wire → OpenAI 兼容基类（原 protocol builder）。
    let openai_wire = create_llm_provider(&with_wire(config("kimi"), Wire::OpenAi))
        .expect("kimi with openai wire");
    assert!(is_type::<OpenAiProvider>(&openai_wire));
}

#[test]
fn test_anthropic_wire_requires_base_url() {
    // vendor + anthropic wire 必须显式配置 base_url（官方端点仅适用于
    // anthropic protocol 自身）。
    let mut cfg = with_wire(config("kimi"), Wire::Anthropic);
    cfg.base_url = None;
    let err = match create_llm_provider(&cfg) {
        Ok(_) => panic!("expected missing base_url to fail"),
        Err(err) => err,
    };
    assert!(err.contains("base_url"), "unexpected error: {err}");
}

#[test]
fn test_anthropic_wire_constructs() {
    // kimi + anthropic wire + base_url + api_key → 构造成功。
    let cfg = with_wire(config("kimi"), Wire::Anthropic);
    let provider = create_llm_provider(&cfg).expect("kimi anthropic wire provider");
    assert!(is_type::<AnthropicProvider>(&provider));
}

#[test]
fn test_existing_protocols_regression() {
    // 全部 10 个 protocol 在默认 wire 下构造行为不变：仅 anthropic 走
    // Anthropic 报文，其余走各自 OpenAI 兼容路由。
    for protocol in [
        "openai",
        "bigmodel",
        "opencode",
        "opencode-go",
        "aliyun",
        "anthropic",
        "ark",
        "deepseek",
        "kimi",
        "generic",
    ] {
        let provider =
            create_llm_provider(&config(protocol)).unwrap_or_else(|e| panic!("{protocol}: {e}"));
        assert_eq!(
            is_type::<AnthropicProvider>(&provider),
            protocol == "anthropic",
            "unexpected provider type for {protocol}"
        );
    }
}

#[test]
fn test_registry_protocols_in_matrix() {
    // 防止 visp-llm 注册表与 visp-config wire 能力矩阵数据漂移：注册表中的
    // 每个 protocol 都必须在矩阵中可查（新增 protocol 时同步补矩阵）。
    //
    // `aliyun` 是唯一例外：它不走 chat wire（原生文生图端点 + DashScope
    // 专属 chat 端点），因此不收录于 WIRE_MATRIX（见 visp-config
    // `config.rs` 的矩阵注释）。这里显式豁免并保留断言，确保其余 protocol
    // 与矩阵保持一致；不得为通过测试而往矩阵里加 aliyun。
    for (protocol, _) in REGISTRY {
        if *protocol == "aliyun" {
            continue;
        }
        assert!(
            supported_wires(protocol).is_some(),
            "protocol '{protocol}' missing from visp-config wire matrix"
        );
    }
}
