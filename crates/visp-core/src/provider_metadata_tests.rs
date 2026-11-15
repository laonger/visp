use super::*;

#[test]
fn test_provider_metadata_has_required_fields() {
    let meta = ProviderMetadata {
        protocol: "anthropic".into(),
        provider: "anthropic".into(),
        wire: "anthropic".into(),
        model: "claude-sonnet-4-20250514".into(),
        finish_reasons: vec!["end_turn".into()],
        input_tokens: 105,
        output_tokens: 420,
        cache_read_input_tokens: Some(200),
        cache_creation_input_tokens: Some(52),
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 1234,
    };
    assert_eq!(meta.protocol, "anthropic");
    assert_eq!(meta.provider, "anthropic");
    assert_eq!(meta.wire, "anthropic");
    assert_eq!(meta.model, "claude-sonnet-4-20250514");
    assert_eq!(meta.finish_reasons, vec!["end_turn"]);
    assert_eq!(meta.input_tokens, 105);
    assert_eq!(meta.output_tokens, 420);
    assert_eq!(meta.cache_read_input_tokens, Some(200));
    assert_eq!(meta.cache_creation_input_tokens, Some(52));
    assert_eq!(meta.latency_ms, 1234);
}

#[test]
fn test_provider_metadata_has_required_fields_cache_none() {
    // 当 cache 字段为 None 时（如 OpenAI）
    let meta = ProviderMetadata {
        protocol: "openai".into(),
        provider: "openai".into(),
        wire: "openai".into(),
        model: "gpt-4o".into(),
        finish_reasons: vec!["stop".into()],
        input_tokens: 50,
        output_tokens: 100,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 567,
    };
    assert_eq!(meta.protocol, "openai");
    assert_eq!(meta.provider, "openai");
    assert_eq!(meta.wire, "openai");
    assert_eq!(meta.model, "gpt-4o");
    assert_eq!(meta.finish_reasons, vec!["stop"]);
    assert_eq!(meta.input_tokens, 50);
    assert_eq!(meta.output_tokens, 100);
    assert_eq!(meta.cache_read_input_tokens, None);
    assert_eq!(meta.cache_creation_input_tokens, None);
    assert_eq!(meta.latency_ms, 567);
}

#[test]
fn test_provider_metadata_serializes_to_json() {
    let meta = ProviderMetadata {
        protocol: "anthropic".into(),
        provider: "anthropic".into(),
        wire: "anthropic".into(),
        model: "claude-sonnet-4-20250514".into(),
        finish_reasons: vec!["end_turn".into()],
        input_tokens: 105,
        output_tokens: 420,
        cache_read_input_tokens: Some(200),
        cache_creation_input_tokens: Some(52),
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 1234,
    };
    let json = serde_json::to_string(&meta).expect("serialize ProviderMetadata");
    // 验证包含所有必需字段
    assert!(json.contains(r#""protocol":"anthropic""#));
    assert!(json.contains(r#""provider":"anthropic""#));
    assert!(json.contains(r#""wire":"anthropic""#));
    assert!(json.contains(r#""model":"claude-sonnet-4-20250514""#));
    assert!(json.contains(r#""finish_reasons":["end_turn"]"#));
    assert!(json.contains(r#""input_tokens":105"#));
    assert!(json.contains(r#""output_tokens":420"#));
    assert!(json.contains(r#""cache_read_input_tokens":200"#));
    assert!(json.contains(r#""cache_creation_input_tokens":52"#));
    assert!(json.contains(r#""latency_ms":1234"#));
}

#[test]
fn test_provider_metadata_deserializes_from_json() {
    let json = r#"{
        "protocol": "openai",
        "provider": "openai",
        "wire": "openai",
        "model": "gpt-4o",
        "finish_reasons": ["stop"],
        "input_tokens": 50,
        "output_tokens": 100,
        "cache_read_input_tokens": null,
        "cache_creation_input_tokens": null,
        "latency_ms": 567
    }"#;
    let meta: ProviderMetadata = serde_json::from_str(json).expect("deserialize ProviderMetadata");
    assert_eq!(meta.protocol, "openai");
    assert_eq!(meta.provider, "openai");
    assert_eq!(meta.wire, "openai");
    assert_eq!(meta.model, "gpt-4o");
    assert_eq!(meta.finish_reasons, vec!["stop"]);
    assert_eq!(meta.input_tokens, 50);
    assert_eq!(meta.output_tokens, 100);
    assert_eq!(meta.cache_read_input_tokens, None);
    assert_eq!(meta.cache_creation_input_tokens, None);
    assert_eq!(meta.latency_ms, 567);
}

/// 旧消息（D14 之前）不含 protocol/provider 字段，反序列化应成功且两字段为空串。
#[test]
fn test_provider_metadata_deserializes_legacy_json_without_protocol_provider() {
    let json = r#"{
        "model": "gpt-4o",
        "finish_reasons": ["stop"],
        "input_tokens": 50,
        "output_tokens": 100,
        "cache_read_input_tokens": null,
        "cache_creation_input_tokens": null,
        "latency_ms": 567
    }"#;
    let meta: ProviderMetadata = serde_json::from_str(json).expect("deserialize legacy JSON");
    assert_eq!(meta.protocol, "");
    assert_eq!(meta.provider, "");
    assert_eq!(meta.wire, "");
    assert_eq!(meta.model, "gpt-4o");
    assert_eq!(meta.latency_ms, 567);
}

#[test]
fn test_provider_metadata_json_roundtrip() {
    let meta = ProviderMetadata {
        protocol: "anthropic".into(),
        provider: "my-anthropic".into(),
        wire: "anthropic".into(),
        model: "claude-sonnet-4-20250514".into(),
        finish_reasons: vec!["end_turn".into()],
        input_tokens: 105,
        output_tokens: 420,
        cache_read_input_tokens: Some(200),
        cache_creation_input_tokens: Some(52),
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 1234,
    };
    let json = serde_json::to_string(&meta).unwrap();
    let deserialized: ProviderMetadata = serde_json::from_str(&json).unwrap();
    assert_eq!(deserialized, meta);
}

#[test]
fn test_metadata_wire_roundtrip() {
    let meta = ProviderMetadata {
        protocol: "kimi".into(),
        provider: "kimi".into(),
        wire: "openai".into(),
        model: "kimi-k2".into(),
        finish_reasons: vec!["stop".into()],
        input_tokens: 10,
        output_tokens: 20,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 99,
    };
    let json = serde_json::to_string(&meta).expect("serialize ProviderMetadata");
    let deserialized: ProviderMetadata =
        serde_json::from_str(&json).expect("deserialize ProviderMetadata");
    assert_eq!(deserialized.wire, "openai");
    assert_eq!(deserialized, meta);
}

#[test]
fn test_metadata_wire_backward_compat() {
    // 旧消息（无 wire 字段）必须能反序列化，wire 回落为空串。
    let json = r#"{
        "protocol": "anthropic",
        "provider": "anthropic",
        "model": "claude-sonnet-4-20250514",
        "finish_reasons": ["end_turn"],
        "input_tokens": 105,
        "output_tokens": 420,
        "cache_read_input_tokens": null,
        "cache_creation_input_tokens": null,
        "latency_ms": 1234
    }"#;
    let meta: ProviderMetadata = serde_json::from_str(json).expect("deserialize legacy JSON");
    assert_eq!(meta.wire, "");
    assert_eq!(meta.protocol, "anthropic");
}

/// 旧消息（不含缓存 ttl 明细字段）反序列化应成功，两字段为 None。
#[test]
fn test_provider_metadata_deserializes_legacy_json_without_cache_ttl_fields() {
    let json = r#"{
        "protocol": "kimi",
        "provider": "kimi",
        "wire": "anthropic",
        "model": "kimi-k2",
        "finish_reasons": ["stop"],
        "input_tokens": 100,
        "output_tokens": 20,
        "cache_read_input_tokens": 10,
        "cache_creation_input_tokens": 150,
        "latency_ms": 88
    }"#;
    let meta: ProviderMetadata = serde_json::from_str(json).expect("deserialize legacy JSON");
    assert_eq!(meta.cache_creation_5m_input_tokens, None);
    assert_eq!(meta.cache_creation_1h_input_tokens, None);
    assert_eq!(meta.cache_creation_input_tokens, Some(150));
}

/// 含对象形态明细的 JSON 应正确读入两字段。
#[test]
fn test_provider_metadata_deserializes_cache_ttl_details() {
    let json = r#"{
        "protocol": "kimi",
        "provider": "kimi",
        "wire": "anthropic",
        "model": "kimi-k2",
        "finish_reasons": ["stop"],
        "input_tokens": 100,
        "output_tokens": 20,
        "cache_read_input_tokens": 10,
        "cache_creation_input_tokens": 150,
        "cache_creation_5m_input_tokens": 120,
        "cache_creation_1h_input_tokens": 30,
        "latency_ms": 88
    }"#;
    let meta: ProviderMetadata = serde_json::from_str(json).expect("deserialize JSON");
    assert_eq!(meta.cache_creation_5m_input_tokens, Some(120));
    assert_eq!(meta.cache_creation_1h_input_tokens, Some(30));
}

/// 含明细 → 序列化 → 反序列化 roundtrip 值不变。
#[test]
fn test_provider_metadata_cache_ttl_json_roundtrip() {
    let meta = ProviderMetadata {
        protocol: "kimi".into(),
        provider: "kimi".into(),
        wire: "anthropic".into(),
        model: "kimi-k2".into(),
        finish_reasons: vec!["stop".into()],
        input_tokens: 100,
        output_tokens: 20,
        cache_read_input_tokens: Some(10),
        cache_creation_input_tokens: Some(150),
        cache_creation_5m_input_tokens: Some(120),
        cache_creation_1h_input_tokens: Some(30),
        latency_ms: 88,
    };
    let json = serde_json::to_string(&meta).expect("serialize ProviderMetadata");
    let deserialized: ProviderMetadata =
        serde_json::from_str(&json).expect("deserialize ProviderMetadata");
    assert_eq!(deserialized, meta);
    assert_eq!(deserialized.cache_creation_5m_input_tokens, Some(120));
    assert_eq!(deserialized.cache_creation_1h_input_tokens, Some(30));
}

/// 两字段为 None 时序列化输出不应出现这两个键（skip_serializing_if 生效）。
#[test]
fn test_provider_metadata_skips_none_cache_ttl_fields_on_serialize() {
    let meta = ProviderMetadata {
        protocol: "anthropic".into(),
        provider: "anthropic".into(),
        wire: "anthropic".into(),
        model: "claude-sonnet-4-20250514".into(),
        finish_reasons: vec!["end_turn".into()],
        input_tokens: 105,
        output_tokens: 420,
        cache_read_input_tokens: Some(200),
        cache_creation_input_tokens: Some(52),
        cache_creation_5m_input_tokens: None,
        cache_creation_1h_input_tokens: None,
        latency_ms: 1234,
    };
    let json = serde_json::to_string(&meta).expect("serialize ProviderMetadata");
    assert!(!json.contains("cache_creation_5m_input_tokens"));
    assert!(!json.contains("cache_creation_1h_input_tokens"));
}
