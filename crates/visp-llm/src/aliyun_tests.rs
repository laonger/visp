//! Aliyun（百炼）薄包装测试。
//!
//! 覆盖两部分：
//! 1. chat：委托持有 [`DashScopeProfile`] 的基类实例，`protocol=aliyun`；
//! 2. 文生图：DashScope 原生端点与响应解析行为不回归。
//!
//! 设计依据：`docs/design/2026-11-13-visp-design-openai-compat-profiles.md`
//! §3.3「aliyun 薄包装例外」。

use crate::aliyun::{AliyunProvider, compatible_chat_base, parse_dashscope_image_url};
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::OpenAiCompatProfile;
use crate::openai::profiles::DashScopeProfile;

const ROOT: &str = "https://llm-ji63pi09aiovbq89.cn-beijing.maas.aliyuncs.com";

fn test_provider() -> AliyunProvider {
    AliyunProvider::new("sk-test".to_string(), ROOT.to_string())
}

// ---------- chat：委托 + DashScopeProfile ----------

#[test]
fn test_compatible_chat_base_appends_compatible_mode() {
    assert_eq!(
        compatible_chat_base(ROOT),
        format!("{ROOT}/compatible-mode/v1")
    );
}

#[test]
fn test_compatible_chat_base_trims_trailing_slash() {
    assert_eq!(
        compatible_chat_base(&format!("{ROOT}/")),
        format!("{ROOT}/compatible-mode/v1")
    );
}

#[test]
fn test_chat_delegate_metadata_defaults_to_aliyun() {
    let p = test_provider();
    assert_eq!(p.chat_metadata_labels(), ("aliyun", "aliyun"));
}

#[test]
fn test_chat_delegate_metadata_is_injectable() {
    // 工厂按 LlmModelConfig 注入 protocol/provider
    let p = test_provider().with_provider_metadata("aliyun", Some("bailian".to_string()), "openai");
    assert_eq!(p.chat_metadata_labels(), ("aliyun", "bailian"));
}

#[test]
fn test_chat_delegate_uses_dashscope_profile_defaults() {
    // DashScopeProfile 全部扩展点取默认，与基类默认行为一致；
    // 通过委托实例的 reasoning 策略确认 Profile 已接入委托管线。
    let p = test_provider();
    assert_eq!(
        p.chat_reasoning_policy(),
        DashScopeProfile::new().reasoning_echo_policy()
    );
    assert_eq!(p.chat_reasoning_policy(), ReasoningEchoPolicy::Passthrough);
}

#[test]
fn test_chat_delegate_cache_semantics_included_in_input() {
    // chat 走 OpenAI 兼容口径（prompt_tokens 已含缓存命中）→ 锚点只取 input。
    use visp_core::provider::{CacheSemantics, LlmProvider};
    let p = test_provider();
    assert_eq!(p.cache_semantics(), CacheSemantics::IncludedInInput);
}

// ---------- 文生图：原生端点（不回归） ----------

#[test]
fn test_dashscope_image_url() {
    let p = test_provider();
    assert_eq!(
        p.dashscope_image_url(),
        format!("{ROOT}/api/v1/services/aigc/multimodal-generation/generation")
    );
}

#[test]
fn test_openai_compatible_base_url_has_compatible_mode() {
    // chat base_url 带 /compatible-mode/v1；文生图根地址不带该后缀。
    assert!(compatible_chat_base(ROOT).ends_with("/compatible-mode/v1"));
    let p = test_provider();
    assert!(!p.dashscope_image_url().contains("/compatible-mode/v1"));
}

#[test]
fn test_new_trims_trailing_slash() {
    let p = AliyunProvider::new("sk-test".to_string(), "https://example.com/".to_string());
    assert_eq!(
        p.dashscope_image_url(),
        "https://example.com/api/v1/services/aigc/multimodal-generation/generation"
    );
}

#[test]
fn test_provider_created_via_lib() {
    // Smoke test: the provider type is constructible and Send+Sync usable via Arc<dyn LlmProvider>
    use std::sync::Arc;
    use visp_core::provider::LlmProvider;
    let p: Arc<dyn LlmProvider> = Arc::new(test_provider());
    // trait object usable
    let _ = &p;
}

#[tokio::test]
async fn test_image_generation_routes_to_native_image_path() {
    // image_generation=true 时 chat_stream 必须走原生文生图分支：
    // 该分支在发请求前先提取 user prompt，空 messages 立即返回 400，
    // 因此无需网络即可证明路由到原生端点（而非 chat 兼容端点）。
    use visp_config::LlmConfig;
    use visp_core::error::LlmError;
    use visp_core::provider::LlmProvider;

    let p = test_provider();
    let cfg = LlmConfig {
        model: "qwen-image-3.0-pro".to_string(),
        image_generation: true,
        ..Default::default()
    };
    let cancel = tokio_util::sync::CancellationToken::new();

    let err = p
        .chat_stream(&[], &[], &cfg, &cancel)
        .await
        .err()
        .expect("image path without user message must fail before network");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 400);
            assert!(message.contains("No user message found"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn test_parse_dashscope_image_url_real_response() {
    // Real qwen-image-3.0-pro response shape:
    // output.choices[0].message.content[0].image
    let resp = serde_json::json!({
        "request_id": "b7de2f21-afda-9efb-8f8d-3c9c561bfc1b",
        "output": {
            "choices": [{
                "message": {
                    "content": [
                        { "image": "https://dashscope-a717.oss-accelerate.aliyuncs.com/img.png?Expires=1" }
                    ]
                }
            }]
        }
    });
    let url = parse_dashscope_image_url(&resp).unwrap();
    assert!(url.starts_with("https://dashscope-a717.oss-accelerate.aliyuncs.com/img.png"));
}

#[test]
fn test_parse_dashscope_image_url_picks_image_over_text() {
    // content 数组可能同时含 image 与 text 项，必须取 image 项
    let resp = serde_json::json!({
        "output": {
            "choices": [{
                "message": {
                    "content": [
                        { "text": "generated image" },
                        { "image": "https://example.com/result.png" }
                    ]
                }
            }]
        }
    });
    let url = parse_dashscope_image_url(&resp).unwrap();
    assert_eq!(url, "https://example.com/result.png");
}

#[test]
fn test_parse_dashscope_image_url_missing_image() {
    let resp = serde_json::json!({
        "output": {
            "choices": [{
                "message": {
                    "content": [{ "text": "no image here" }]
                }
            }]
        }
    });
    assert!(parse_dashscope_image_url(&resp).is_err());
}

#[test]
fn test_parse_dashscope_image_url_empty_content() {
    let resp = serde_json::json!({ "output": { "choices": [] } });
    assert!(parse_dashscope_image_url(&resp).is_err());
}
