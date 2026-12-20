//! Loopback-only client for local OpenAI-compatible model endpoints.
//!
//! The endpoint must be a literal loopback IP (`127.0.0.0/8` or `::1`) over
//! plain HTTP. Redirects and proxies are disabled; timeouts are finite and
//! the response body is capped. Errors carry no provider, host or content
//! text.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::Read;
use std::net::IpAddr;
use std::ops::ControlFlow;
use std::time::Duration;

/// A chat message. Tool results are untrusted data carried as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMessage {
    System(String),
    User(String),
    Tool { id: String, text: String },
}

/// Tunables for [`LocalAiClient`].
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderError {
    pub kind: ProviderErrorKind,
}

impl ProviderError {
    fn new(kind: ProviderErrorKind) -> Self {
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
        };
        f.write_str(text)
    }
}
impl std::error::Error for ProviderError {}

pub struct LocalAiClient {
    base_url: String,
    model: String,
    agent: ureq::Agent,
    config: ClientConfig,
}

fn validate_endpoint(endpoint: &str) -> Result<String, ClientError> {
    let rest = endpoint.strip_prefix("http://").ok_or(ClientError)?;
    if rest.is_empty() || rest.contains(['?', '#', '@']) {
        return Err(ClientError);
    }
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (rest, None),
    };
    if let Some(p) = path
        && !p.is_empty()
    {
        return Err(ClientError);
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (ip, after) = rest.split_once(']').ok_or(ClientError)?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            _ => return Err(ClientError),
        };
        (ip, port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let ip: IpAddr = host.parse().map_err(|_| ClientError)?;
    if !ip.is_loopback() {
        return Err(ClientError);
    }
    let port = match port {
        Some(p) => {
            let n: u16 = p.parse().map_err(|_| ClientError)?;
            if n == 0 {
                return Err(ClientError);
            }
            n
        }
        None => 80,
    };
    let host_str = if ip.is_ipv6() {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    Ok(format!("http://{host_str}:{port}"))
}

impl LocalAiClient {
    pub fn new(endpoint: &str, model: &str, config: ClientConfig) -> Result<Self, ClientError> {
        let base_url = validate_endpoint(endpoint)?;
        if model.trim().is_empty() {
            return Err(ClientError);
        }
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(config.connect_timeout))
            .timeout_per_read(Some(config.read_timeout))
            .timeout_per_write(Some(config.read_timeout))
            .build()
            .new_agent();
        Ok(Self {
            base_url,
            model: model.to_owned(),
            agent,
            config,
        })
    }

    pub fn complete(
        &self,
        messages: &[ChatMessage],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<String, ProviderError> {
        let payload = serde_json::json!({
            "model": self.model,
            "stream": true,
            "messages": messages.iter().map(|m| match m {
                ChatMessage::System(t) => serde_json::json!({"role": "system", "content": t}),
                ChatMessage::User(t) => serde_json::json!({"role": "user", "content": t}),
                ChatMessage::Tool { id, text } => serde_json::json!({"role": "tool", "tool_call_id": id, "content": text}),
            }).collect::<Vec<_>>(),
        });
        let url = format!("{}/v1/chat/completions", self.base_url);
        let response = self
            .agent
            .post(&url)
            .header("Accept", "text/event-stream")
            .send_json(payload)
            .map_err(map_ureq_error)?;
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(ProviderError::new(ProviderErrorKind::Unavailable));
        }
        let mut reader = response.into_body().into_reader();
        let mut total = 0usize;
        let mut full = String::new();
        let mut line: Vec<u8> = Vec::new();
        loop {
            // Read at most one byte past the remaining budget, so a
            // newline-free body is rejected as TooLarge without waiting
            // for EOF or allocating unboundedly.
            let remaining = self.config.max_response_bytes.saturating_sub(total);
            let allowance = (remaining + 1).clamp(1, 8192);
            let mut chunk = vec![0u8; allowance];
            let n = reader
                .by_ref()
                .take(allowance as u64)
                .read(&mut chunk)
                .map_err(map_io_error)?;
            if n == 0 {
                break;
            }
            if n > remaining {
                return Err(ProviderError::new(ProviderErrorKind::TooLarge));
            }
            total += n;
            chunk.truncate(n);
            for &byte in &chunk {
                if byte == b'\n' {
                    if handle_line(&line, &mut full, sink)? {
                        return Ok(full);
                    }
                    line.clear();
                } else {
                    line.push(byte);
                }
            }
        }
        // EOF before [DONE] (including empty/non-SSE bodies).
        Err(bad_response())
    }
}

/// Process one complete line; returns `Ok(true)` only on `[DONE]`.
fn handle_line(
    line: &[u8],
    full: &mut String,
    sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
) -> Result<bool, ProviderError> {
    let line = std::str::from_utf8(line).map_err(|_| bad_response())?;
    let Some(data) = line.trim().strip_prefix("data:") else {
        return Ok(false);
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(true);
    }
    if data.is_empty() {
        return Ok(false);
    }
    let value: serde_json::Value = serde_json::from_str(data).map_err(|_| bad_response())?;
    let choices = value
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .filter(|c| !c.is_empty())
        .ok_or_else(bad_response)?;
    let delta = choices[0]
        .get("delta")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(bad_response)?;
    let text = match delta.get("content") {
        None | Some(serde_json::Value::Null) => return Ok(false),
        Some(serde_json::Value::String(s)) => s.as_str(),
        Some(_) => return Err(bad_response()),
    };
    if !text.is_empty() {
        if sink(text).is_break() {
            return Err(ProviderError::new(ProviderErrorKind::Cancelled));
        }
        full.push_str(text);
    }
    Ok(false)
}

fn bad_response() -> ProviderError {
    ProviderError::new(ProviderErrorKind::BadResponse)
}

fn is_timeout_io(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::TimedOut {
        return true;
    }
    // ureq may wrap a timeout in an io error carrying the ureq error as source.
    if let Some(inner) = e.get_ref()
        && let Some(ureq_err) = inner.downcast_ref::<ureq::Error>()
        && matches!(ureq_err, ureq::Error::Timeout(_))
    {
        return true;
    }
    false
}

fn map_io_error(e: std::io::Error) -> ProviderError {
    if is_timeout_io(&e) {
        ProviderError::new(ProviderErrorKind::Timeout)
    } else if e.kind() == std::io::ErrorKind::InvalidData {
        bad_response()
    } else {
        ProviderError::new(ProviderErrorKind::Unavailable)
    }
}

fn map_ureq_error(err: ureq::Error) -> ProviderError {
    match err {
        ureq::Error::Timeout(_) => ProviderError::new(ProviderErrorKind::Timeout),
        ureq::Error::Io(e) if is_timeout_io(&e) => ProviderError::new(ProviderErrorKind::Timeout),
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::InvalidData => bad_response(),
        _ => ProviderError::new(ProviderErrorKind::Unavailable),
    }
}
