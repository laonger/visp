use super::*;

#[test]
fn test_kimi_profile_defaults() {
    let p = super::KimiProfile::new();
    assert_eq!(p.usage_semantics(), crate::openai::usage::UsageSemantics::Cumulative);
}
