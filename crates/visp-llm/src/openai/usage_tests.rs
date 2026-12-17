use super::*;
use serde_json::json;

fn raw(input: u64, output: u64) -> RawUsage {
    RawUsage {
        input_tokens: input,
        output_tokens: output,
        ..RawUsage::default()
    }
}

// --- 1. Cumulative 差分：最终值收敛于末块快照 ---

#[test]
fn test_cumulative_running_total_converges_to_last_snapshot() {
    let mut acc = UsageAccumulator::new(UsageSemantics::Cumulative);

    assert_eq!(
        acc.push(&raw(10, 5)),
        Some(UsageDelta {
            input_tokens: 10,
            output_tokens: 5,
            ..UsageDelta::default()
        })
    );
    assert_eq!(
        acc.push(&raw(20, 9)),
        Some(UsageDelta {
            input_tokens: 10,
            output_tokens: 4,
            ..UsageDelta::default()
        })
    );
    assert_eq!(
        acc.push(&raw(30, 14)),
        Some(UsageDelta {
            input_tokens: 10,
            output_tokens: 5,
            ..UsageDelta::default()
        })
    );

    let totals = acc.totals();
    assert_eq!(totals.input_tokens, 30);
    assert_eq!(totals.output_tokens, 14);
}

// --- 2. Cumulative 中间块缺 usage：相邻 seen 差值正确 ---

#[test]
fn test_cumulative_missing_middle_chunk_uses_adjacent_seen_delta() {
    let mut acc = UsageAccumulator::new(UsageSemantics::Cumulative);

    acc.push(&raw(10, 20));
    // 中间块完全缺 usage（提取阶段填 0），不应回退 seen
    assert_eq!(acc.push(&raw(0, 0)), None);
    // 下一块快照相对上一次 seen 的差即期间消耗
    assert_eq!(
        acc.push(&raw(30, 50)),
        Some(UsageDelta {
            input_tokens: 20,
            output_tokens: 30,
            ..UsageDelta::default()
        })
    );

    let totals = acc.totals();
    assert_eq!(totals.input_tokens, 30);
    assert_eq!(totals.output_tokens, 50);
}

// --- 3. Delta 直加：opencode 形态逐块累加 ---

#[test]
fn test_delta_mode_accumulates_each_chunk() {
    let mut acc = UsageAccumulator::new(UsageSemantics::Delta);

    assert_eq!(
        acc.push(&raw(3, 2)),
        Some(UsageDelta {
            input_tokens: 3,
            output_tokens: 2,
            ..UsageDelta::default()
        })
    );
    assert_eq!(
        acc.push(&raw(4, 1)),
        Some(UsageDelta {
            input_tokens: 4,
            output_tokens: 1,
            ..UsageDelta::default()
        })
    );

    let totals = acc.totals();
    assert_eq!(totals.input_tokens, 7);
    assert_eq!(totals.output_tokens, 3);
}

// --- 3b. opencode 快照形态：prompt 恒定、completion 流内累计 ---
// 网关实测形态：每帧 usage 的 prompt_tokens 恒定（46），completion_tokens
// 流内累计（1→12→…→2251）。Cumulative 差分收敛于末帧；Delta 逐帧累加
// 会把 input 膨胀 chunk 数倍（曾导致单请求虚报 3388 万 token）。
#[test]
fn test_snapshot_shape_cumulative_converges_delta_inflates() {
    let frames = [(46u64, 1u64), (46, 12), (46, 120), (46, 2251)];
    let raws: Vec<RawUsage> = frames.iter().map(|(i, o)| raw(*i, *o)).collect();

    let mut acc = UsageAccumulator::new(UsageSemantics::Cumulative);
    for r in &raws {
        acc.push(r);
    }
    let totals = acc.totals();
    assert_eq!(totals.input_tokens, 46, "快照形态下 input 应收敛于末帧值");
    assert_eq!(
        totals.output_tokens, 2251,
        "快照形态下 output 应收敛于末帧值"
    );

    let mut acc = UsageAccumulator::new(UsageSemantics::Delta);
    for r in &raws {
        acc.push(r);
    }
    let inflated = acc.totals();
    assert_eq!(
        inflated.input_tokens, 184,
        "Delta 语义下 input 被逐帧累加膨胀"
    );
    assert!(inflated.input_tokens > totals.input_tokens);
}

// --- 4. cost 单值：取最后一次非 None 覆盖 ---

#[test]
fn test_cost_takes_last_non_none() {
    for semantics in [UsageSemantics::Cumulative, UsageSemantics::Delta] {
        let mut acc = UsageAccumulator::new(semantics);

        acc.push(&RawUsage {
            cost: None,
            ..RawUsage::default()
        });
        acc.push(&RawUsage {
            cost: Some(0.001),
            ..RawUsage::default()
        });
        // 中间块无 cost 不应清空已见值
        acc.push(&RawUsage {
            cost: None,
            ..RawUsage::default()
        });
        assert_eq!(acc.cost(), Some(0.001));

        acc.push(&RawUsage {
            cost: Some(0.002),
            ..RawUsage::default()
        });
        assert_eq!(acc.cost(), Some(0.002));
    }
}

// --- 5. 字段缺失填 0（D6）---

#[test]
fn test_missing_fields_default_to_zero() {
    // raw_usage 里缺少任意字段时，归一化字段保持 0，不引入 Option
    let usage = RawUsage::with_raw_usage(json!({ "prompt_tokens": 12 }));
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(usage.cache_read_input_tokens, 0);
    assert_eq!(usage.cache_creation_input_tokens, 0);
    assert_eq!(usage.cost, None);
    assert_eq!(usage.raw_usage, json!({ "prompt_tokens": 12 }));

    let zero = RawUsage::default();
    assert_eq!(zero.input_tokens, 0);
    assert_eq!(zero.raw_usage, Value::Null);

    let mut acc = UsageAccumulator::new(UsageSemantics::Cumulative);
    assert_eq!(acc.push(&zero), None);
    assert_eq!(acc.totals(), UsageTotals::default());
}

// --- 6. input/cache 口径不变量：input 不叠加 cache（B1）---

#[test]
fn test_input_does_not_include_cache_added_again() {
    // input = cache_read + cache_creation + 未缓存部分（重叠口径）。
    // 累加器只搬运 input 原始总量，绝不再叠加 cache 两字段。
    let usage = RawUsage {
        input_tokens: 100,
        output_tokens: 20,
        cache_read_input_tokens: 40,
        cache_creation_input_tokens: 10,
        ..RawUsage::default()
    };

    for semantics in [UsageSemantics::Cumulative, UsageSemantics::Delta] {
        let mut acc = UsageAccumulator::new(semantics);
        acc.push(&usage);
        let totals = acc.totals();
        assert_eq!(totals.input_tokens, 100);
        assert_eq!(totals.cache_read_input_tokens, 40);
        assert_eq!(totals.cache_creation_input_tokens, 10);
        assert_ne!(
            totals.input_tokens,
            totals.cache_read_input_tokens + totals.cache_creation_input_tokens,
            "B1：input 是含 cache 的厂商原始总量，不得等于 cache 之和"
        );
    }
}
