use serde_json::json;
use visp_config::LlmConfig;
use visp_core::message::Message;

use super::ArkProfile;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::build_openai_request_with_profile;
use crate::openai::profile::{OpenAiCompatProfile, UsageRequestOptions};
use crate::openai::usage::{UsageAccumulator, UsageSemantics};

#[test]
fn test_ark_profile_defaults() {
    let p = ArkProfile::new();
    // 唯一差异：Ark 专属累计模式（D9）。
    assert_eq!(
        p.usage_request_options(),
        UsageRequestOptions::ChunkIncludeUsage
    );
    // 其余同默认：快照语义用 Cumulative 差分收敛，不得用 Delta 逐块相加。
    assert_eq!(p.usage_semantics(), UsageSemantics::Cumulative);
    assert_eq!(p.reasoning_echo_policy(), ReasoningEchoPolicy::Passthrough);
    assert_eq!(p.default_base_url(), None);
}

#[test]
fn test_request_body_contains_chunk_include_usage() {
    let p = ArkProfile::new();
    let config = LlmConfig {
        model: "doubao-seed-1-6".into(),
        ..Default::default()
    };
    let req = build_openai_request_with_profile(&[Message::user("Hi")], &[], &config, &p);

    assert_eq!(
        req["stream_options"]["chunk_include_usage"].as_bool(),
        Some(true)
    );
    // 不再携带 OpenAI 专属的 include_usage（累计路径按调研文档只发 chunk_include_usage）。
    assert!(req["stream_options"].get("include_usage").is_none());
}

#[test]
fn test_cumulative_snapshots_converge_via_diff() {
    let p = ArkProfile::new();
    // chunk_include_usage 的典型流：每个内容块都带"截至当前"的累计快照。
    let chunks = [
        json!({
            "choices": [{"index": 0, "delta": {"content": "你"}, "finish_reason": null}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
        }),
        json!({
            "choices": [{"index": 0, "delta": {"content": "好"}, "finish_reason": null}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}
        }),
        json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 15, "total_tokens": 25}
        }),
    ];

    let mut acc = UsageAccumulator::new(p.usage_semantics());
    let mut deltas = Vec::new();
    for chunk in &chunks {
        let raw = p
            .extract_chunk_usage(chunk)
            .expect("每个累计快照块都应提取出 usage");
        // 提取阶段 cache 两字段恒为 0（D7），raw_usage 原样透传。
        assert_eq!(raw.cache_read_input_tokens, 0);
        assert_eq!(raw.cache_creation_input_tokens, 0);
        assert_eq!(
            raw.raw_usage["total_tokens"],
            chunk["usage"]["total_tokens"]
        );
        deltas.push(acc.push(&raw).expect("累计快照应有增量"));
    }

    // 逐块差分：input 只在首块计入，output 增量为 1 / 1 / 13。
    assert_eq!(
        deltas
            .iter()
            .map(|d| (d.input_tokens, d.output_tokens))
            .collect::<Vec<_>>(),
        vec![(10, 1), (0, 1), (0, 13)]
    );

    // 收敛于末块快照，而非逐块相加（否则 output 会变成 18）。
    let totals = acc.totals();
    assert_eq!(totals.input_tokens, 10);
    assert_eq!(totals.output_tokens, 15);
}

#[test]
fn test_economy_model_usage_on_finish_reason_chunk() {
    let p = ArkProfile::new();
    // deepseek-v4-1-flash-economy-260910 例外：usage 挂在带 finish_reason 的
    // 内容块上、无独立用量块；默认提取按块取数，无需重写。
    let chunk = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12}
    });
    let raw = p
        .extract_chunk_usage(&chunk)
        .expect("尾内容块上的 usage 应被提取");
    assert_eq!(raw.input_tokens, 8);
    assert_eq!(raw.output_tokens, 4);
}
