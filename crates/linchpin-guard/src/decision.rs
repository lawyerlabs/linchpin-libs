//! Pipeline decisions and block reasons.

/// The outcome of running a request through a [`Pipeline`](super::Pipeline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// All stages passed; the (possibly rewritten) request may proceed.
    Allow,
    /// A stage refused the request; it must not reach a model.
    Block(BlockCode),
}

/// Why a request was refused.
///
/// Codes are stable strings for logs and error responses. They must never
/// carry request content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockCode(pub &'static str);

impl BlockCode {
    /// A stage explicitly refused the request.
    pub const STAGE_REFUSED: Self = Self("stage_refused");
    /// A stage errored and the pipeline failed closed.
    pub const STAGE_ERROR: Self = Self("stage_error");
    /// The request exceeded a configured size limit.
    pub const TOO_LARGE: Self = Self("too_large");
}
