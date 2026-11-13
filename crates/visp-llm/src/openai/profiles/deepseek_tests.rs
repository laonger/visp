use super::*;

#[test]
fn test_deepseek_profile_defaults() {
    let p = super::DeepSeekProfile::new();
    assert_eq!(p.usage_semantics(), crate::openai::usage::UsageSemantics::Cumulative);
}
