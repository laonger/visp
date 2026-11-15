//! `factory.rs` 单元测试：protocol 字符串解析到正确的 provider 类型。

use std::any::{Any, TypeId};
use std::sync::Arc;

use visp_config::{LlmModelConfig, Wire, supported_wires};
use visp_core::provider::LlmProvider;

use crate::aliyun::AliyunProvider;
use crate::anthropic::AnthropicProvider;
use crate::anthropic::profiles::{
    ArkProfile as AnthropicArkProfile, BigModelProfile as AnthropicBigModelProfile,
    DeepSeekProfile as AnthropicDeepSeekProfile, GenericProfile as AnthropicGenericProfile,
    KimiProfile as AnthropicKimiProfile, OfficialProfile as AnthropicOfficialProfile,
    OpencodeProfile as AnthropicOpencodeProfile,
};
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

fn as_anthropic(provider: &Arc<dyn LlmProvider>) -> &AnthropicProvider {
    let any: &dyn Any = &**provider;
    any.downcast_ref::<AnthropicProvider>()
        .expect("expected AnthropicProvider")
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
fn test_generic_anthropic_wire_requires_base_url() {
    // generic 无默认端点：anthropic wire 且未配置 base_url → 构造期报错。
    let mut cfg = with_wire(config("generic"), Wire::Anthropic);
    cfg.base_url = None;
    let err = match create_llm_provider(&cfg) {
        Ok(_) => panic!("expected missing base_url to fail"),
        Err(err) => err,
    };
    assert!(err.contains("base_url"), "unexpected error: {err}");
    assert!(err.contains("generic"), "unexpected error: {err}");
}

#[test]
fn test_generic_anthropic_wire_with_explicit_base_url() {
    // generic + anthropic wire + 显式 base_url → 构造成功并挂 GenericProfile。
    let cfg = with_wire(config("generic"), Wire::Anthropic);
    let provider = create_llm_provider(&cfg).expect("generic anthropic wire provider");
    assert_eq!(
        as_anthropic(&provider).profile_type_id(),
        TypeId::of::<AnthropicGenericProfile>()
    );
}

#[test]
fn test_anthropic_wire_constructs() {
    // kimi + anthropic wire + base_url + api_key → 构造成功。
    let cfg = with_wire(config("kimi"), Wire::Anthropic);
    let provider = create_llm_provider(&cfg).expect("kimi anthropic wire provider");
    assert!(is_type::<AnthropicProvider>(&provider));
}

// --- 工厂按 vendor 分发 Anthropic Profile + base_url 三级解析 ---

#[test]
fn test_anthropic_wire_dispatches_vendor_profiles() {
    // vendor + anthropic wire + 无显式 base_url → 构造成功，Profile 按
    // vendor 挂载，base_url 取各自默认端点。
    for (vendor, expected_profile, expected_base_url) in [
        (
            "ark",
            TypeId::of::<AnthropicArkProfile>(),
            "https://ark.cn-beijing.volces.com/api/v3",
        ),
        (
            "bigmodel",
            TypeId::of::<AnthropicBigModelProfile>(),
            "https://open.bigmodel.cn/api/anthropic",
        ),
        (
            "deepseek",
            TypeId::of::<AnthropicDeepSeekProfile>(),
            "https://api.deepseek.com/anthropic",
        ),
        (
            "kimi",
            TypeId::of::<AnthropicKimiProfile>(),
            "https://api.moonshot.cn/anthropic",
        ),
        (
            "opencode",
            TypeId::of::<AnthropicOpencodeProfile>(),
            "https://opencode.ai/zen",
        ),
    ] {
        let mut cfg = with_wire(config(vendor), Wire::Anthropic);
        cfg.base_url = None;
        cfg.provider = Some(vendor.to_string());
        let provider = create_llm_provider(&cfg).unwrap_or_else(|e| panic!("{vendor}: {e}"));
        assert!(is_type::<AnthropicProvider>(&provider));
        let anthropic = as_anthropic(&provider);
        assert_eq!(anthropic.profile_type_id(), expected_profile, "{vendor}");
        assert_eq!(anthropic.base_url_for_test(), expected_base_url, "{vendor}");
    }
}

#[test]
fn test_anthropic_wire_unknown_protocol_errors_without_fallback() {
    // 矩阵-工厂一致性：未知 protocol 走 anthropic wire 时报错，不静默回退
    // official 行为（防止 WIRE_MATRIX 新增条目漏写 Profile 分支被掩盖）。
    // registry 校验在 create_llm_provider 上游，这里直接测构造函数。
    let mut cfg = with_wire(config("some-future-vendor"), Wire::Anthropic);
    cfg.base_url = None;
    let err = match super::build_anthropic_with_wire(&cfg) {
        Err(err) => err,
        Ok(_) => panic!("unknown protocol must error"),
    };
    assert!(
        err.contains("no Anthropic Profile branch"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_anthropic_wire_matrix_declares_profile_for_every_anthropic_protocol() {
    // WIRE_MATRIX 中声明 anthropic wire 的每个 protocol 在工厂均有 Profile
    // 分支（经 create_llm_provider 完整路径逐一构造验证）。
    for protocol in [
        "anthropic",
        "kimi",
        "deepseek",
        "opencode",
        "generic",
        "ark",
        "bigmodel",
    ] {
        let wires = supported_wires(protocol)
            .unwrap_or_else(|| panic!("{protocol} missing from WIRE_MATRIX"));
        assert!(
            wires.contains(&Wire::Anthropic),
            "{protocol} should declare anthropic wire"
        );
        let mut cfg = with_wire(config(protocol), Wire::Anthropic);
        if protocol == "generic" {
            // generic 无 Profile 默认端点，需显式 base_url（三级解析第三级）。
            cfg.base_url = Some("https://gateway.example".to_string());
        } else if protocol != "anthropic" {
            cfg.base_url = None; // 非 official vendor 验证 Profile 默认端点路径
        }
        create_llm_provider(&cfg).unwrap_or_else(|e| panic!("{protocol} anthropic wire: {e}"));
    }
}

#[test]
fn test_anthropic_official_fallback_uses_official_endpoint() {
    // provider = "anthropic" 且无显式 base_url → OfficialProfile + 官方端点。
    let mut cfg = with_wire(config("anthropic"), Wire::Anthropic);
    cfg.base_url = None;
    let provider = create_llm_provider(&cfg).expect("official anthropic provider");
    let anthropic = as_anthropic(&provider);
    assert_eq!(
        anthropic.profile_type_id(),
        TypeId::of::<AnthropicOfficialProfile>()
    );
    assert_eq!(anthropic.base_url_for_test(), "https://api.anthropic.com");
}

#[test]
fn test_explicit_base_url_overrides_profile_default() {
    // kimi + 显式 base_url → 显式值优先于 Profile 默认端点。
    let mut cfg = with_wire(config("kimi"), Wire::Anthropic);
    cfg.base_url = Some("https://kimi-proxy.example/v1".to_string());
    let provider = create_llm_provider(&cfg).expect("kimi anthropic provider");
    let anthropic = as_anthropic(&provider);
    assert_eq!(
        anthropic.profile_type_id(),
        TypeId::of::<AnthropicKimiProfile>()
    );
    assert_eq!(
        anthropic.base_url_for_test(),
        "https://kimi-proxy.example/v1"
    );
}

#[test]
fn test_anthropic_wire_matrix_vendors_construct_end_to_end() {
    // visp-config 矩阵已允许 ark/bigmodel 走 anthropic wire；工厂完整构造
    // 路径（create_llm_provider）必须端到端可用，且无需显式 base_url。
    for (vendor, expected_profile) in [
        ("ark", TypeId::of::<AnthropicArkProfile>()),
        ("bigmodel", TypeId::of::<AnthropicBigModelProfile>()),
    ] {
        let wires = supported_wires(vendor).expect("vendor in wire matrix");
        assert!(
            wires.contains(&Wire::Anthropic),
            "{vendor} should support anthropic wire"
        );
        let mut cfg = with_wire(config(vendor), Wire::Anthropic);
        cfg.base_url = None;
        let provider = create_llm_provider(&cfg).unwrap_or_else(|e| panic!("{vendor}: {e}"));
        assert!(is_type::<AnthropicProvider>(&provider));
        assert_eq!(
            as_anthropic(&provider).profile_type_id(),
            expected_profile,
            "{vendor}"
        );
    }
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
