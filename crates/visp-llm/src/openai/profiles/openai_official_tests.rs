use super::OpenAiOfficialProfile;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::OpenAiCompatProfile;
use crate::openai::profile::UsageRequestOptions;
use crate::openai::usage::UsageSemantics;

#[test]
fn official_profile_uses_all_defaults() {
    let profile = OpenAiOfficialProfile;
    assert_eq!(
        profile.usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
    assert_eq!(profile.usage_semantics(), UsageSemantics::Cumulative);
    assert_eq!(
        profile.cache_semantics(),
        visp_core::provider::CacheSemantics::IncludedInInput
    );
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::Passthrough
    );
    assert_eq!(profile.default_base_url(), None);
}
