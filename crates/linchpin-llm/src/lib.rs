//! Transport-neutral core for Linchpin LLM providers.
//!
//! Request/response types and error hygiene only: no endpoint policy, no
//! chat or extraction semantics. Provider crates decide where requests may
//! go; this crate decides what a request and an error look like. Errors
//! carry no provider, host or content text.

#![forbid(unsafe_code)]

use std::fmt;
use std::time::Duration;

/// A chat message. Tool results are untrusted data carried as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    System(String),
    User(String),
    Assistant(String),
    Tool { id: String, text: String },
}

/// Token counts reported by the provider, rather than estimated locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: Option<u64>,
}

/// A verified complete response and any usage reported for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub text: String,
    pub usage: Option<Usage>,
}

/// Tunables for provider clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub max_response_bytes: usize,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(120),
            max_response_bytes: 1024 * 1024,
        }
    }
}

/// Bad endpoint or model configuration. Carries no supplied text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientError;

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid endpoint or model configuration")
    }
}
impl std::error::Error for ClientError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderErrorKind {
    Unavailable,
    BadResponse,
    Timeout,
    TooLarge,
    Cancelled,
    OutcomeUnknown,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderError {
    pub kind: ProviderErrorKind,
}

impl ProviderError {
    pub fn new(kind: ProviderErrorKind) -> Self {
        Self { kind }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self.kind {
            ProviderErrorKind::Unavailable => "model provider unavailable",
            ProviderErrorKind::BadResponse => "model provider returned a bad response",
            ProviderErrorKind::Timeout => "model provider timed out",
            ProviderErrorKind::TooLarge => "model provider response too large",
            ProviderErrorKind::Cancelled => "model request cancelled",
            ProviderErrorKind::OutcomeUnknown => "request sent, outcome unknown",
            ProviderErrorKind::Refused => "provider refused the request",
        };
        f.write_str(text)
    }
}
impl std::error::Error for ProviderError {}
