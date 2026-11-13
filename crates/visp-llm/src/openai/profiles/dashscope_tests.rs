use super::*;

#[test]
fn test_dashscope_profile_defaults() {
    let p = super::DashScopeProfile::new();
    assert_eq!(p.usage_semantics(), crate::openai::usage::UsageSemantics::Cumulative);
}
