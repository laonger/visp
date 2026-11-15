//! Anthropic 兼容 Profile 的厂商差异测试（计划步骤 3a / Lane B）。
//!
//! 覆盖：默认 base_url、缓存标记策略（InMessages / TopLevelOnly / None）、
//! 以及 `adjust_request_body` / `extra_headers` 的默认恒等/空实现。

use serde_json::json;
use visp_config::LlmConfig;
use visp_core::message::{Message, ToolDefinition};

use crate::anthropic::build_anthropic_request_with_profile;
use crate::anthropic::profile::AnthropicCompatProfile;
use crate::anthropic::profiles::{
    ArkProfile, BigModelProfile, DeepSeekProfile, GenericProfile, KimiProfile, OfficialProfile,
    OpencodeProfile,
};

// --- 测试夹具 ---

fn request_config() -> LlmConfig {
    LlmConfig {
        use_tool: true,
        ..Default::default()
    }
}

fn test_messages() -> Vec<Message> {
    vec![Message::system("You are helpful."), Message::user("Hi")]
}

fn test_tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "get_weather".to_string(),
            description: "Get weather".to_string(),
            parameters: json!({ "type": "object" }),
            category: "test".to_string(),
        },
        ToolDefinition {
            name: "get_time".to_string(),
            description: "Get time".to_string(),
            parameters: json!({ "type": "object" }),
            category: "test".to_string(),
        },
    ]
}

fn build(profile: &dyn AnthropicCompatProfile) -> serde_json::Value {
    build_anthropic_request_with_profile(
        &test_messages(),
        &test_tools(),
        &request_config(),
        profile,
    )
}

fn ephemeral() -> serde_json::Value {
    json!({ "type": "ephemeral" })
}

// --- 1. 默认 base_url ---

#[test]
fn test_default_base_urls_per_vendor() {
    assert_eq!(
        OfficialProfile::new().default_base_url(),
        Some("https://api.anthropic.com")
    );
    assert_eq!(GenericProfile::new().default_base_url(), None);

    assert_eq!(
        ArkProfile::new().default_base_url(),
        Some("https://ark.cn-beijing.volces.com/api/v3")
    );
    assert_eq!(
        DeepSeekProfile::new().default_base_url(),
        Some("https://api.deepseek.com/anthropic")
    );
    assert_eq!(
        KimiProfile::new().default_base_url(),
        Some("https://api.moonshot.cn/anthropic")
    );
    assert_eq!(
        BigModelProfile::new().default_base_url(),
        Some("https://open.bigmodel.cn/api/anthropic")
    );
    assert_eq!(
        OpencodeProfile::new().default_base_url(),
        Some("https://opencode.ai/zen")
    );
}

// --- 2. Kimi：TopLevelOnly ---

#[test]
fn test_kimi_top_level_only_cache_strategy() {
    let req = build(&KimiProfile::new());

    // 消息体内不得出现缓存标记
    assert!(req["system"][0].get("cache_control").is_none());
    for (i, tool) in req["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .enumerate()
    {
        assert!(
            tool.get("cache_control").is_none(),
            "kimi tools[{i}] 不应携带 cache_control"
        );
    }

    // 顶层注入标记
    assert_eq!(req["cache_control"], ephemeral());
    assert!(
        !serde_json::to_string(&req["messages"])
            .unwrap()
            .contains("cache_control")
    );
}

// --- 3. DeepSeek：None ---

#[test]
fn test_deepseek_no_cache_marker_at_all() {
    let req = build(&DeepSeekProfile::new());

    assert!(req.get("cache_control").is_none());
    assert!(req["system"][0].get("cache_control").is_none());
    for tool in req["tools"].as_array().expect("tools array") {
        assert!(tool.get("cache_control").is_none());
    }
    assert!(
        !serde_json::to_string(&req)
            .unwrap()
            .contains("cache_control"),
        "deepseek 请求体不得包含任何 cache_control"
    );
}

// --- 4. Ark / BigModel / Opencode：InMessages（official 基线） ---

fn assert_in_messages(profile: &dyn AnthropicCompatProfile, name: &str) {
    let req = build(profile);

    // system 尾条带标记（当前实现 system 为单块数组）
    let system = req["system"].as_array().expect("system array");
    let last_system = system.last().expect("system block");
    assert_eq!(
        last_system["cache_control"],
        ephemeral(),
        "{name} system 尾条应携带 cache_control"
    );

    // tools 最后一个带标记，前面的不带
    let tools = req["tools"].as_array().expect("tools array");
    let (last, rest) = tools.split_last().expect("non-empty tools");
    assert_eq!(
        last["cache_control"],
        ephemeral(),
        "{name} tools 最后一个应携带 cache_control"
    );
    for (i, tool) in rest.iter().enumerate() {
        assert!(
            tool.get("cache_control").is_none(),
            "{name} tools[{i}] 不应携带 cache_control"
        );
    }

    // 顶层不注入
    assert!(
        req.get("cache_control").is_none(),
        "{name} 顶层不应携带 cache_control"
    );
}

#[test]
fn test_in_messages_vendors_match_official_baseline() {
    let official = build(&OfficialProfile::new());

    for (profile, name) in [
        (&ArkProfile::new() as &dyn AnthropicCompatProfile, "ark"),
        (&BigModelProfile::new(), "bigmodel"),
        (&OpencodeProfile::new(), "opencode"),
    ] {
        assert_in_messages(profile, name);
        // InMessages 厂商的请求体与 official 基线完全一致
        assert_eq!(build(profile), official, "{name} 应与 official 基线一致");
    }
}

// --- 5. adjust_request_body / extra_headers 默认 ---

fn assert_identity_adjust_and_empty_headers(profile: &dyn AnthropicCompatProfile, name: &str) {
    let mut body = json!({ "model": "x", "stream": true });
    let before = body.clone();
    profile.adjust_request_body(&mut body);
    assert_eq!(body, before, "{name} adjust_request_body 应为恒等");

    assert!(
        profile.extra_headers(&LlmConfig::default()).is_empty(),
        "{name} extra_headers 默认应为空"
    );
}

#[test]
fn test_vendor_profiles_use_default_adjust_and_headers() {
    for (profile, name) in [
        (&ArkProfile::new() as &dyn AnthropicCompatProfile, "ark"),
        (&DeepSeekProfile::new(), "deepseek"),
        (&KimiProfile::new(), "kimi"),
        (&BigModelProfile::new(), "bigmodel"),
        (&OpencodeProfile::new(), "opencode"),
        (&OfficialProfile::new(), "official"),
        (&GenericProfile::new(), "generic"),
    ] {
        assert_identity_adjust_and_empty_headers(profile, name);
    }
}
