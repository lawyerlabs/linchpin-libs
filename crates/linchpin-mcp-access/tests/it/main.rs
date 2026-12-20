use linchpin_mcp_access::{
    AdmissionInput, CONTRACT_VERSION, CredentialKind, Decision, PolicyState, ReasonCode, decide,
};

fn outcome(
    credential: CredentialKind,
    credential_verified: bool,
    policy: PolicyState,
) -> (Decision, ReasonCode) {
    let verdict = decide(AdmissionInput {
        credential,
        credential_verified,
        policy,
    });
    (verdict.decision, verdict.reason)
}

#[test]
fn contract_basic_vectors() {
    // Mirrors linchpin/contracts/shared/mcp/session-admission/vectors/basic.json.
    let cases = [
        (
            CredentialKind::Agent,
            true,
            PolicyState::Enabled,
            Decision::Allowed,
            ReasonCode::POLICY_ENABLED,
        ),
        (
            CredentialKind::Agent,
            true,
            PolicyState::Disabled,
            Decision::Denied,
            ReasonCode::POLICY_DISABLED,
        ),
        (
            CredentialKind::User,
            true,
            PolicyState::Enabled,
            Decision::Denied,
            ReasonCode::WRONG_CREDENTIAL_TYPE,
        ),
        (
            CredentialKind::Agent,
            true,
            PolicyState::Missing,
            Decision::Unavailable,
            ReasonCode::POLICY_MISSING,
        ),
        (
            CredentialKind::Agent,
            true,
            PolicyState::Unreadable,
            Decision::Unavailable,
            ReasonCode::POLICY_UNREADABLE,
        ),
        (
            CredentialKind::Agent,
            true,
            PolicyState::Malformed,
            Decision::Unavailable,
            ReasonCode::POLICY_MALFORMED,
        ),
        (
            CredentialKind::Agent,
            false,
            PolicyState::Enabled,
            Decision::Unavailable,
            ReasonCode::CREDENTIAL_UNVERIFIABLE,
        ),
    ];
    for (credential, verified, policy, decision, reason) in cases {
        assert_eq!(outcome(credential, verified, policy), (decision, reason));
    }
}

#[test]
fn unknown_and_stale_policy_fail_closed() {
    assert_eq!(
        outcome(CredentialKind::Agent, true, PolicyState::UnknownValue),
        (Decision::Unavailable, ReasonCode::POLICY_UNKNOWN_VALUE)
    );
    assert_eq!(
        outcome(CredentialKind::Agent, true, PolicyState::Stale),
        (Decision::Unavailable, ReasonCode::POLICY_STALE)
    );
}

#[test]
fn only_verified_agent_with_enabled_policy_is_allowed() {
    let policies = [
        PolicyState::Enabled,
        PolicyState::Disabled,
        PolicyState::Missing,
        PolicyState::Unreadable,
        PolicyState::Malformed,
        PolicyState::UnknownValue,
        PolicyState::Stale,
    ];
    for credential in [
        CredentialKind::Agent,
        CredentialKind::User,
        CredentialKind::Device,
    ] {
        for verified in [true, false] {
            for policy in policies {
                let verdict = decide(AdmissionInput {
                    credential,
                    credential_verified: verified,
                    policy,
                });
                let expected_allowed = credential == CredentialKind::Agent
                    && verified
                    && policy == PolicyState::Enabled;
                assert_eq!(verdict.decision == Decision::Allowed, expected_allowed);
                if verdict.decision == Decision::Allowed {
                    assert_eq!(verdict.reason, ReasonCode::POLICY_ENABLED);
                } else {
                    assert_ne!(verdict.reason, ReasonCode::POLICY_ENABLED);
                }
            }
        }
    }
}

#[test]
fn contract_version_is_one() {
    assert_eq!(CONTRACT_VERSION, 1);
}
