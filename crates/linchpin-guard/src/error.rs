//! Stage errors. Errors must never echo request content.

/// Failure from a [`Stage`](super::Stage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardError(pub String);

impl std::fmt::Display for GuardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "guard stage error: {}", self.0)
    }
}

impl std::error::Error for GuardError {}
