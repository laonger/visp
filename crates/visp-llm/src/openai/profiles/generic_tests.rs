use super::GenericProfile;
use crate::openai::ReasoningEchoPolicy;
use crate::openai::profile::OpenAiCompatProfile;
use crate::openai::profile::UsageRequestOptions;
use crate::openai::usage::UsageSemantics;

#[test]
fn generic_profile_matches_official_defaults() {
    let profile = GenericProfile;
    assert_eq!(
        profile.usage_request_options(),
        UsageRequestOptions::StreamOptions
    );
    assert_eq!(profile.usage_semantics(), UsageSemantics::Cumulative);
    assert_eq!(
        profile.reasoning_echo_policy(),
        ReasoningEchoPolicy::Passthrough
    );
    assert_eq!(profile.default_base_url(), None);
}
