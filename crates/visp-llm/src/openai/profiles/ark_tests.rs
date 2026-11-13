use super::*;

#[test]
fn test_ark_profile_defaults() {
    let p = super::ArkProfile::new();
    assert_eq!(p.usage_semantics(), crate::openai::usage::UsageSemantics::Cumulative);
}
