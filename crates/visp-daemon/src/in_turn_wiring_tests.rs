//! 回合内压缩配置贯通与装配注入测试（计划步骤 4b 的 4 条用例）。
//!
//! 装配本身由 `main.rs` 完成（无法在单测里跑完整启动），这里验证：
//! - `[compaction.in_turn]` → `CompactionPolicy.in_turn` 全字段映射；
//! - 未注入执行器时 core 守卫整体跳过，回合起点压缩策略不受影响；
//! - `apply_to_sub_agents` 两种取值下子 agent 守卫行为正确；
//! - `docs/examples/daemon.example.toml` 可加载且 `in_turn` 字段齐全。

use visp_config::{CompactionSection, DaemonConfig, InTurnSection};
use visp_core::compaction::{
    InTurnPolicy, InTurnTriggerInput, TurnFoldState, evaluate_in_turn_trigger, guards_allow,
};

use crate::compactor::policy_from_section;

fn custom_in_turn_section() -> InTurnSection {
    InTurnSection {
        enabled: true,
        apply_to_sub_agents: false,
        trigger_ratio: 0.55,
        min_iteration: 7,
        keep_recent_iterations: 4,
        max_per_turn: 6,
        max_summary_tokens: 987,
        failure_cooldown_iterations: 11,
    }
}

fn custom_in_turn_policy() -> InTurnPolicy {
    InTurnPolicy {
        enabled: true,
        apply_to_sub_agents: false,
        trigger_ratio: 0.55,
        min_iteration: 7,
        keep_recent_iterations: 4,
        max_per_turn: 6,
        max_summary_tokens: 987,
        failure_cooldown_iterations: 11,
    }
}

#[test]
fn policy_from_section_maps_in_turn() {
    // 全字段映射：逐字段构造非默认值，避免「恰好等于默认值」的假通过。
    let section = CompactionSection {
        in_turn: custom_in_turn_section(),
        ..CompactionSection::default()
    };
    let policy = policy_from_section(&section);
    assert_eq!(policy.in_turn, custom_in_turn_policy());

    // 主开关关闭时回合内总开关一并关闭，但其它子字段仍原样映射。
    let disabled = CompactionSection {
        enabled: false,
        in_turn: custom_in_turn_section(),
        ..CompactionSection::default()
    };
    let disabled_policy = policy_from_section(&disabled);
    assert!(!disabled_policy.enabled);
    assert!(!disabled_policy.in_turn.enabled);
    assert_eq!(
        InTurnPolicy {
            enabled: false,
            ..custom_in_turn_policy()
        },
        disabled_policy.in_turn
    );
}

#[test]
fn not_injected_skips_silently() {
    let policy = InTurnPolicy {
        enabled: true,
        apply_to_sub_agents: true,
        trigger_ratio: 0.5,
        min_iteration: 1,
        keep_recent_iterations: 0,
        max_per_turn: 5,
        max_summary_tokens: 500,
        failure_cooldown_iterations: 0,
    };
    let state = TurnFoldState::default();

    let decision = |injected: bool| {
        evaluate_in_turn_trigger(&InTurnTriggerInput {
            policy: &policy,
            compactor_injected: injected,
            is_sub_agent: false,
            iteration: 5,
            state: &state,
            anchor_prompt_tokens: Some(10_000),
            pending_append_tokens: 0,
            view_tokens: 0,
            available_tokens: 1_000,
        })
    };

    // 未注入：即使占用远超触发线，也整体跳过（无错误、无副作用）。
    assert!(
        !decision(false).triggered,
        "not injected must skip silently"
    );
    // 注入后其余条件不变：证明跳过仅由注入与否导致。
    assert!(
        decision(true).triggered,
        "injected + over line must trigger"
    );

    // 回合起点压缩策略独立映射，不受回合内注入口径影响。
    let turn_start = policy_from_section(&CompactionSection::default());
    assert!(turn_start.enabled, "turn-start compaction stays enabled");
}

#[test]
fn sub_agent_toggle_both_ways() {
    let base = InTurnPolicy {
        enabled: true,
        apply_to_sub_agents: true,
        trigger_ratio: 0.5,
        min_iteration: 1,
        keep_recent_iterations: 0,
        max_per_turn: 5,
        max_summary_tokens: 500,
        failure_cooldown_iterations: 0,
    };
    let state = TurnFoldState::default();

    // 判定在 core 内依据 agent_kind：主 agent 永远不受该开关限制。
    assert!(guards_allow(&base, true, false, 5, &state));

    // 子 agent：apply_to_sub_agents 两种取值分别放行 / 拦截。
    assert!(
        guards_allow(&base, true, true, 5, &state),
        "apply_to_sub_agents=true allows sub agent"
    );
    let blocked = InTurnPolicy {
        apply_to_sub_agents: false,
        ..base.clone()
    };
    assert!(
        !guards_allow(&blocked, true, true, 5, &state),
        "apply_to_sub_agents=false blocks sub agent"
    );

    // daemon 注入路径：配置两种取值都如实到达 policy。
    for apply in [true, false] {
        let section = CompactionSection {
            in_turn: InTurnSection {
                apply_to_sub_agents: apply,
                ..InTurnSection::default()
            },
            ..CompactionSection::default()
        };
        assert_eq!(
            policy_from_section(&section).in_turn.apply_to_sub_agents,
            apply
        );
    }
}

#[test]
fn example_toml_parses() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir
        .join("..")
        .join("..")
        .join("docs")
        .join("examples")
        .join("daemon.example.toml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()));

    // 可加载：示例中的 [compaction.in_turn] 全为注释 → 取默认值。
    let config: DaemonConfig = visp_config::load_config(Some(&path))
        .unwrap_or_else(|e| panic!("加载 {} 失败: {e}", path.display()));
    assert_eq!(config.compaction.in_turn, InTurnSection::default());

    // 字段齐全：示例段演示了设计 §3.4 的全部 8 个字段。
    for key in [
        "enabled",
        "apply_to_sub_agents",
        "trigger_ratio",
        "min_iteration",
        "keep_recent_iterations",
        "max_per_turn",
        "max_summary_tokens",
        "failure_cooldown_iterations",
    ] {
        assert!(
            text.contains(key),
            "daemon.example.toml 缺少 in_turn 字段 {key}"
        );
    }
}
