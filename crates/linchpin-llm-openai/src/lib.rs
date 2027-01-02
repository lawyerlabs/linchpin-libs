//! OpenAI-compatible provider for `linchpin-llm` (llama.cpp, Ollama, OpenAI).
//!
//! Two ways to reach a server:
//!
//! - [`OpenAiClient::new`]: plain HTTP to a literal loopback IP
//!   (`127.0.0.0/8` or `::1`) only, with no API key.
//! - [`OpenAiClient::with_https`]: verified HTTPS to a base URL that the
//!   caller supplies, with an optional API key sent as a bearer token.
//!
//! There is no plain HTTP path to another computer. HTTPS trusts only the
//! public Mozilla roots (`webpki-roots`), so a server with a private or
//! self-signed certificate is refused. Verification cannot be turned off.
//! Redirects and proxies are disabled; timeouts are finite and the response
//! body is capped.

#![forbid(unsafe_code)]

use linchpin_llm::{
    ClientConfig, ClientError, Completion, Message, ProviderError, ProviderErrorKind, Usage,
};
use std::fmt;
use std::io::Read;
use std::net::IpAddr;
use std::ops::ControlFlow;
use std::time::Instant;
use ureq::Timeout as UreqTimeout;
use ureq::http::{HeaderValue, Uri};
use ureq::tls::{RootCerts, TlsConfig};

/// A response from a non-streaming chat completion request.
///
/// All provider-reported metadata is optional: the provider may omit any
/// of these fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatResponse {
    /// The assistant's reply text.
    pub text: String,
    /// Token counts reported by the provider, if any.
    pub usage: Option<Usage>,
    /// The model identifier reported in the response, if any.
    pub model: Option<String>,
    /// The provider name reported in the response (e.g. OpenRouter), if any.
    pub provider: Option<String>,
}

pub struct OpenAiClient {
    base_url: String,
    model: String,
    authorization: Option<HeaderValue>,
    agent: ureq::Agent,
    config: ClientConfig,
}

/// Why [`OpenAiClient::with_https`] refused its arguments. Carries no
/// supplied text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    /// The base URL, API key or model is not usable.
    Invalid,
    /// The base URL ends in `/v1`, which the client appends itself.
    BaseUrlEndsInV1,
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => ClientError.fmt(f),
            Self::BaseUrlEndsInV1 => f.write_str(
                "base URL must not end in /v1: remove /v1, \
                 the client appends /v1/chat/completions",
            ),
        }
    }
}
impl std::error::Error for EndpointError {}

/// Check an `https://` base URL and return it without trailing slashes.
fn validate_https_base(base_url: &str) -> Result<String, EndpointError> {
    if !base_url.starts_with("https://") || base_url.contains(['?', '#']) {
        return Err(EndpointError::Invalid);
    }
    let uri: Uri = base_url.parse().map_err(|_| EndpointError::Invalid)?;
    let authority = uri.authority().ok_or(EndpointError::Invalid)?;
    if authority.as_str().contains('@') || authority.host().is_empty() {
        return Err(EndpointError::Invalid);
    }
    // `Uri` accepts an empty or out-of-range port, so check it here.
    match authority.as_str().strip_prefix(authority.host()) {
        Some("") => {}
        Some(port)
            if port
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .is_some_and(|p| p != 0) => {}
        _ => return Err(EndpointError::Invalid),
    }
    let path = uri.path().trim_end_matches('/');
    if path
        .rsplit('/')
        .next()
        .is_some_and(|last| last.eq_ignore_ascii_case("v1"))
    {
        return Err(EndpointError::BaseUrlEndsInV1);
    }
    Ok(format!("https://{authority}{path}"))
}

/// Check a plain HTTP endpoint: a literal loopback IP and no path.
fn validate_loopback(endpoint: &str) -> Result<String, ClientError> {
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

impl OpenAiClient {
    /// Plain HTTP to a server on this computer. The endpoint must be a
    /// literal loopback IP with no path; no API key is sent.
    pub fn new(endpoint: &str, model: &str, config: ClientConfig) -> Result<Self, ClientError> {
        let base_url = validate_loopback(endpoint)?;
        if model.trim().is_empty() {
            return Err(ClientError);
        }
        let agent_config = Self::agent_config(&config);
        Ok(Self::build(base_url, model, None, config, agent_config))
    }

    /// Verified HTTPS to `base_url`, which may hold a path prefix. The client
    /// appends `/v1/chat/completions`, so the URL must not end in `/v1`. It
    /// must not hold user information, a query or a fragment. `api_key`, if
    /// given, is sent as a bearer token.
    ///
    /// Only the public Mozilla roots are trusted: a server with a private or
    /// self-signed certificate is refused.
    pub fn with_https(
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
        config: ClientConfig,
    ) -> Result<Self, EndpointError> {
        let tls = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
        Self::https_with_tls(base_url, api_key, model, config, tls)
    }

    /// Private so that only this crate's tests can choose other roots.
    fn https_with_tls(
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
        config: ClientConfig,
        tls: TlsConfig,
    ) -> Result<Self, EndpointError> {
        let base_url = validate_https_base(base_url)?;
        if model.trim().is_empty() {
            return Err(EndpointError::Invalid);
        }
        let authorization = match api_key {
            None => None,
            Some(key) if key.trim().is_empty() => return Err(EndpointError::Invalid),
            Some(key) => {
                let mut value = HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| EndpointError::Invalid)?;
                value.set_sensitive(true);
                Some(value)
            }
        };
        let agent_config = Self::agent_config(&config).https_only(true).tls_config(tls);
        Ok(Self::build(
            base_url,
            model,
            authorization,
            config,
            agent_config,
        ))
    }

    fn agent_config(
        config: &ClientConfig,
    ) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
        ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(config.read_timeout))
            .timeout_connect(Some(config.connect_timeout))
            .timeout_per_read(Some(config.read_timeout))
            .timeout_per_write(Some(config.read_timeout))
    }

    fn build(
        base_url: String,
        model: &str,
        authorization: Option<HeaderValue>,
        config: ClientConfig,
        agent_config: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    ) -> Self {
        Self {
            base_url,
            model: model.to_owned(),
            authorization,
            agent: agent_config.build().new_agent(),
            config,
        }
    }

    /// Send a non-streaming chat completion request.
    ///
    /// `extra_fields` are merged into the request body at the top level.
    /// Reserved keys (`model`, `messages`, `stream`) are silently ignored
    /// if present: they cannot replace the values the client sets.
    ///
    /// Returns the assistant's text, usage, and the model and provider
    /// names reported in the response (each optional).
    pub fn chat(
        &self,
        messages: &[Message],
        extra_fields: serde_json::Map<String, serde_json::Value>,
    ) -> Result<ChatResponse, ProviderError> {
        self.request_non_streaming(messages, extra_fields)
    }

    pub fn complete(
        &self,
        messages: &[Message],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<String, ProviderError> {
        self.request(messages, sink, false)
            .map(|result| result.text)
    }

    /// Request the provider's token counts when supported. Missing counts remain `None`.
    pub fn complete_with_usage(
        &self,
        messages: &[Message],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<Completion, ProviderError> {
        self.request(messages, sink, true)
    }

    fn request(
        &self,
        messages: &[Message],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
        include_usage: bool,
    ) -> Result<Completion, ProviderError> {
        let started = Instant::now();
        let mut payload = streaming_payload(&self.model, messages);
        if include_usage {
            payload["stream_options"] = serde_json::json!({"include_usage": true});
        }
        let url = format!("{}/v1/chat/completions", self.base_url);
        let mut request = self.agent.post(&url).header("Accept", "text/event-stream");
        if let Some(authorization) = &self.authorization {
            request = request.header("Authorization", authorization.clone());
        }
        let response = request.send_json(payload).map_err(|err| match err {
            // A failed TLS handshake, such as a refused certificate, is
            // reported as invalid data. No response arrived.
            ureq::Error::Io(e)
                if url.starts_with("https://") && e.kind() == std::io::ErrorKind::InvalidData =>
            {
                ProviderError::new(ProviderErrorKind::Unavailable)
            }
            err => map_ureq_error(err),
        })?;
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(ProviderError::new(ProviderErrorKind::Unavailable));
        }
        let mut reader = response.into_body().into_reader();
        let mut total = 0usize;
        let mut full = String::new();
        let mut finished = false;
        let mut usage = None;
        let mut line: Vec<u8> = Vec::new();
        loop {
            // Read at most one byte past the remaining budget, so a
            // newline-free body is rejected as TooLarge without waiting
            // for EOF or allocating unboundedly.
            let remaining = self.config.max_response_bytes.saturating_sub(total);
            let allowance = remaining.saturating_add(1).min(8192);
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
                    let done = handle_line(&line, &mut full, &mut finished, &mut usage, sink)?;
                    if started.elapsed() >= self.config.read_timeout {
                        return Err(ProviderError::new(ProviderErrorKind::Timeout));
                    }
                    if done {
                        return Ok(Completion { text: full, usage });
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

    fn request_non_streaming(
        &self,
        messages: &[Message],
        extra_fields: serde_json::Map<String, serde_json::Value>,
    ) -> Result<ChatResponse, ProviderError> {
        let payload = non_streaming_payload(&self.model, messages, extra_fields);
        let url = format!("{}/v1/chat/completions", self.base_url);
        let mut request = self.agent.post(&url);
        if let Some(authorization) = &self.authorization {
            request = request.header("Authorization", authorization.clone());
        }
        let response = request.send_json(payload).map_err(|err| {
            // If ureq's check_status rejected it, re-map the status.
            if let ureq::Error::StatusCode(status) = &err {
                return if (300..400).contains(status) {
                    ProviderError::new(ProviderErrorKind::Unavailable)
                } else {
                    ProviderError::new(ProviderErrorKind::Refused)
                };
            }
            map_non_streaming_ureq_error(err, &url)
        })?;

        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(ProviderError::new(ProviderErrorKind::Unavailable));
        }
        if !(200..300).contains(&status) {
            return Err(ProviderError::new(ProviderErrorKind::Refused));
        }

        // Read entire body with size limit.
        let mut reader = response.into_body().into_reader();
        let mut body = Vec::new();
        let mut total = 0usize;
        loop {
            let remaining = self.config.max_response_bytes.saturating_sub(total);
            let allowance = remaining.saturating_add(1).min(8192);
            let mut chunk = vec![0u8; allowance];
            let n = reader
                .by_ref()
                .take(allowance as u64)
                .read(&mut chunk)
                .map_err(map_non_streaming_io_error)?;
            if n == 0 {
                break;
            }
            if n > remaining {
                return Err(ProviderError::new(ProviderErrorKind::TooLarge));
            }
            total += n;
            body.extend_from_slice(&chunk[..n]);
        }

        if body.is_empty() {
            return Err(bad_response());
        }

        let value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| bad_response())?;

        validate_non_streaming_response(value)
    }
}

/// Validate a non-streaming chat completion response body and extract
/// the text, usage, model and provider.
fn validate_non_streaming_response(
    value: serde_json::Value,
) -> Result<ChatResponse, ProviderError> {
    // Refuse embedded errors.
    if !value["error"].is_null() {
        return Err(bad_response());
    }
    // Refuse tool calls, function calls, or refusals.
    if let Some(choices) = value["choices"].as_array()
        && choices.len() == 1
        && let Some(msg) = choices[0].get("message")
        && (["tool_calls", "function_call", "refusal"].iter().any(|k| {
            msg.get(*k)
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
        }) || msg
            .get("tool_calls")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| !a.is_empty()))
    {
        return Err(bad_response());
    }

    // Exactly one choice.
    let choices = value
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(bad_response)?;
    if choices.len() != 1 {
        return Err(bad_response());
    }

    // finish_reason must be "stop" or absent (null is absent here).
    match choices[0].get("finish_reason") {
        None | Some(serde_json::Value::Null) => {}
        Some(v) if v.as_str() == Some("stop") => {}
        Some(_) => return Err(bad_response()),
    }

    // Extract the message content.
    let msg = choices[0]
        .get("message")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(bad_response)?;

    // Refuse non-assistant role.
    if let Some(role) = msg.get("role")
        && role.as_str() != Some("assistant")
    {
        return Err(bad_response());
    }

    let text = match msg.get("content") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Null) | None => return Err(bad_response()),
        Some(_) => return Err(bad_response()),
    };
    if text.trim().is_empty() {
        return Err(bad_response());
    }

    // Extract usage, if present.
    let usage = value
        .get("usage")
        .filter(|v| !v.is_null())
        .map(|report| {
            let input_tokens = report
                .get("prompt_tokens")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(bad_response)?;
            let output_tokens = report
                .get("completion_tokens")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(bad_response)?;
            let total_tokens = match report.get("total_tokens") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => Some(v.as_u64().ok_or_else(bad_response)?),
            };
            if input_tokens.checked_add(output_tokens).is_none()
                || total_tokens
                    .is_some_and(|total| input_tokens.checked_add(output_tokens) != Some(total))
            {
                return Err(bad_response());
            }
            Ok(Usage {
                input_tokens,
                output_tokens,
                total_tokens,
            })
        })
        .transpose()?;

    // Extract optional model and provider.
    let model = value
        .get("model")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.to_owned());
    let provider = value
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.to_owned());

    Ok(ChatResponse {
        text,
        usage,
        model,
        provider,
    })
}

/// Process one complete line; returns `Ok(true)` only on `[DONE]`.
fn handle_line(
    line: &[u8],
    full: &mut String,
    finished: &mut bool,
    usage: &mut Option<Usage>,
    sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
) -> Result<bool, ProviderError> {
    let line = std::str::from_utf8(line).map_err(|_| bad_response())?;
    let Some(data) = line.trim().strip_prefix("data:") else {
        return Ok(false);
    };
    let data = data.trim();
    if data == "[DONE]" {
        return if *finished && !full.trim().is_empty() {
            Ok(true)
        } else {
            Err(bad_response())
        };
    }
    if data.is_empty() {
        return Ok(false);
    }
    let value: serde_json::Value = serde_json::from_str(data).map_err(|_| bad_response())?;
    if !value["error"].is_null() {
        return Err(bad_response());
    }
    if let Some(report) = value.get("usage").filter(|v| !v.is_null()) {
        let finishes_now = value
            .get("choices")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|choices| choices.len() == 1 && choices[0]["finish_reason"] == "stop");
        if usage.is_some() || (!*finished && !finishes_now) {
            return Err(bad_response());
        }
        let input_tokens = report
            .get("prompt_tokens")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(bad_response)?;
        let output_tokens = report
            .get("completion_tokens")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(bad_response)?;
        let total_tokens = match report.get("total_tokens") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(bad_response)?),
        };
        if input_tokens.checked_add(output_tokens).is_none()
            || total_tokens
                .is_some_and(|total| input_tokens.checked_add(output_tokens) != Some(total))
        {
            return Err(bad_response());
        }
        *usage = Some(Usage {
            input_tokens,
            output_tokens,
            total_tokens,
        });
    }
    let choices = value
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(bad_response)?;
    if choices.is_empty() {
        return if value.get("usage").is_some_and(|v| !v.is_null()) {
            Ok(false)
        } else {
            Err(bad_response())
        };
    }
    if choices.len() != 1
        || *finished
        || !choices[0]["error"].is_null()
        || choices[0]
            .get("index")
            .is_some_and(|v| v.as_u64() != Some(0))
    {
        return Err(bad_response());
    }
    let delta = choices[0]
        .get("delta")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(bad_response)?;
    if delta
        .get("role")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some("assistant"))
        || ["tool_calls", "function_call", "refusal"]
            .iter()
            .any(|key| delta.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Err(bad_response());
    }
    match choices[0].get("finish_reason") {
        None | Some(serde_json::Value::Null) => {}
        Some(value) if value.as_str() == Some("stop") => *finished = true,
        Some(_) => return Err(bad_response()),
    }
    let text = match delta.get("content") {
        None | Some(serde_json::Value::Null) => "",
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

fn map_non_streaming_ureq_error(err: ureq::Error, url: &str) -> ProviderError {
    match err {
        // TLS handshake failure: request never sent.
        ureq::Error::Io(e)
            if url.starts_with("https://") && e.kind() == std::io::ErrorKind::InvalidData =>
        {
            ProviderError::new(ProviderErrorKind::Unavailable)
        }
        // Timeout during connect: request never sent.
        ureq::Error::Timeout(UreqTimeout::Connect) => {
            ProviderError::new(ProviderErrorKind::Unavailable)
        }
        // Any other timeout: request was sent, outcome unknown.
        ureq::Error::Timeout(_) => ProviderError::new(ProviderErrorKind::OutcomeUnknown),
        ureq::Error::Io(e) if is_timeout_io(&e) => {
            ProviderError::new(ProviderErrorKind::OutcomeUnknown)
        }
        _ => ProviderError::new(ProviderErrorKind::Unavailable),
    }
}

fn map_non_streaming_io_error(e: std::io::Error) -> ProviderError {
    if is_timeout_io(&e) {
        ProviderError::new(ProviderErrorKind::OutcomeUnknown)
    } else if e.kind() == std::io::ErrorKind::InvalidData {
        bad_response()
    } else {
        ProviderError::new(ProviderErrorKind::Unavailable)
    }
}

#[cfg(test)]
mod tls_tests;

fn streaming_payload(model: &str, messages: &[Message]) -> serde_json::Value {
    payload_body(model, messages, true)
}

fn non_streaming_payload(
    model: &str,
    messages: &[Message],
    extra_fields: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let reserved: &[_] = &["model", "messages", "stream"];
    let mut payload = payload_body(model, messages, false);
    let obj = payload
        .as_object_mut()
        .expect("payload is always an object");
    for (key, value) in extra_fields {
        if reserved.contains(&key.as_str()) {
            continue;
        }
        obj.insert(key, value);
    }
    payload
}

fn payload_body(model: &str, messages: &[Message], stream: bool) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "stream": stream,
        "messages": messages.iter().map(|m| match m {
            Message::System(t) => serde_json::json!({"role": "system", "content": t}),
            Message::Assistant(t) => serde_json::json!({"role": "assistant", "content": t}),
            Message::User(t) => serde_json::json!({"role": "user", "content": t}),
            Message::Tool { id, text } => serde_json::json!({"role": "tool", "tool_call_id": id, "content": text}),
        }).collect::<Vec<_>>(),
    })
}

#[test]
fn prior_reply_keeps_its_role_when_serialized() {
    let request = streaming_payload(
        "sample",
        &[
            Message::User("first".into()),
            Message::Assistant("reply".into()),
            Message::User("next".into()),
        ],
    );
    assert_eq!(
        request["messages"],
        serde_json::json!([
            {"role":"user","content":"first"},
            {"role":"assistant","content":"reply"},
            {"role":"user","content":"next"}
        ])
    );
}

#[test]
fn non_streaming_payload_sets_stream_false() {
    let p = non_streaming_payload("m", &[], serde_json::Map::new());
    assert_eq!(p["stream"], false);
}

#[test]
fn non_streaming_payload_ignores_reserved_extra_fields() {
    let mut extra = serde_json::Map::new();
    extra.insert("model".into(), serde_json::json!("evil"));
    extra.insert("messages".into(), serde_json::json!("evil"));
    extra.insert("stream".into(), serde_json::json!(true));
    extra.insert("provider".into(), serde_json::json!({"name": "custom"}));
    let p = non_streaming_payload("m", &[Message::User("hi".into())], extra);
    assert_eq!(p["model"], "m");
    assert_eq!(p["stream"], false);
    assert_eq!(p["messages"][0]["content"], "hi");
    assert_eq!(p["provider"]["name"], "custom");
}
