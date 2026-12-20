//! MCP session admission contract v1 (ADR 0010).
//!
//! Decides whether a verified agent may start one product's MCP entry
//! point. The normative contract lives in
//! `lawyerlabs/linchpin-client` at `linchpin/contracts/shared/mcp/session-admission/`.
//!
//! This crate is the I/O-free decision core: the caller reads firm policy,
//! verifies the credential and reports the outcome. It holds no product
//! policy, reads no files and makes no network calls.
//!
//! Fail-closed: missing, malformed, unknown, stale or unverifiable input
//! yields `unavailable`. A denied or unavailable result never starts the
//! MCP protocol loop.

/// Contract version carried by every decision.
pub const CONTRACT_VERSION: u32 = 1;

/// Whether a verified agent may start one product MCP entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    Denied,
    Unavailable,
}

impl Decision {
    /// The contract wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Unavailable => "unavailable",
        }
    }
}

/// A stable contract reason code. Never carries request content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReasonCode(pub &'static str);

impl ReasonCode {
    pub const POLICY_ENABLED: Self = Self("policy_enabled");
    pub const POLICY_DISABLED: Self = Self("policy_disabled");
    pub const WRONG_CREDENTIAL_TYPE: Self = Self("wrong_credential_type");
    pub const POLICY_MISSING: Self = Self("policy_missing");
    pub const POLICY_UNREADABLE: Self = Self("policy_unreadable");
    pub const POLICY_MALFORMED: Self = Self("policy_malformed");
    pub const POLICY_UNKNOWN_VALUE: Self = Self("policy_unknown_value");
    pub const CREDENTIAL_UNVERIFIABLE: Self = Self("credential_unverifiable");
    pub const POLICY_STALE: Self = Self("policy_stale");
    pub const REQUEST_MALFORMED: Self = Self("request_malformed");
}

/// The outcome of evaluating one admission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub decision: Decision,
    pub reason: ReasonCode,
}

/// Who presented the credential. Only an agent may be admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    Agent,
    User,
    Device,
}

/// What the caller observed for the firm policy entry. Failures stay
/// distinct so the CLI and access event report the actual reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyState {
    Enabled,
    Disabled,
    Missing,
    Unreadable,
    Malformed,
    UnknownValue,
    Stale,
}

/// Verified credential facts plus the policy state for
/// firm × product × entry point × agent.
///
/// This is a verification result, not a raw credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionInput {
    pub credential: CredentialKind,
    pub credential_verified: bool,
    pub policy: PolicyState,
}

/// Evaluate the contract decision table.
///
/// Order: credential kind, then credential verification, then policy state.
/// `request_malformed` stays with the caller: the contract does not fix the
/// field-validation rules for this crate's typed input.
pub fn decide(input: AdmissionInput) -> Verdict {
    if input.credential != CredentialKind::Agent {
        return Verdict {
            decision: Decision::Denied,
            reason: ReasonCode::WRONG_CREDENTIAL_TYPE,
        };
    }
    if !input.credential_verified {
        return Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::CREDENTIAL_UNVERIFIABLE,
        };
    }
    match input.policy {
        PolicyState::Enabled => Verdict {
            decision: Decision::Allowed,
            reason: ReasonCode::POLICY_ENABLED,
        },
        PolicyState::Disabled => Verdict {
            decision: Decision::Denied,
            reason: ReasonCode::POLICY_DISABLED,
        },
        PolicyState::Missing => Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::POLICY_MISSING,
        },
        PolicyState::Unreadable => Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::POLICY_UNREADABLE,
        },
        PolicyState::Malformed => Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::POLICY_MALFORMED,
        },
        PolicyState::UnknownValue => Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::POLICY_UNKNOWN_VALUE,
        },
        PolicyState::Stale => Verdict {
            decision: Decision::Unavailable,
            reason: ReasonCode::POLICY_STALE,
        },
    }
}
