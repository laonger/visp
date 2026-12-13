use super::*;

#[test]
fn test_decision_as_str_roundtrip() {
    for decision in [
        ApprovalDecision::Approve,
        ApprovalDecision::Deny,
        ApprovalDecision::AlwaysAllow,
        ApprovalDecision::Interrupted,
    ] {
        assert_eq!(
            ApprovalDecision::from_str(decision.as_str()),
            Some(decision)
        );
    }
}

#[test]
fn test_decision_from_str_unknown() {
    assert_eq!(ApprovalDecision::from_str(""), None);
    assert_eq!(ApprovalDecision::from_str("approved"), None);
}

#[test]
fn test_decision_strings() {
    assert_eq!(ApprovalDecision::Approve.as_str(), "approve");
    assert_eq!(ApprovalDecision::Deny.as_str(), "deny");
    assert_eq!(ApprovalDecision::AlwaysAllow.as_str(), "always_allow");
    assert_eq!(ApprovalDecision::Interrupted.as_str(), "interrupted");
}
