//! OpenRouter provider for `linchpin-llm`.
//!
//! Cloud-only: fixed HTTPS endpoint at `https://openrouter.ai/api/v1`,
//! API-key authenticated. There is no local or loopback mode; importing
//! this crate is a deliberate cloud choice. Redirects are disabled,
//! timeouts are finite, the response body is capped, and errors carry no
//! key, host, or content text.

#![forbid(unsafe_code)]

use linchpin_llm::{ClientConfig, ClientError, Message, ProviderError, ProviderErrorKind};
use std::io::Read;
use std::ops::ControlFlow;

const BASE_URL: &str = "https://openrouter.ai/api/v1";

pub struct OpenRouterClient {
    api_key: String,
    model: String,
    agent: ureq::Agent,
    config: ClientConfig,
}

impl OpenRouterClient {
    pub fn new(api_key: &str, model: &str, config: ClientConfig) -> Result<Self, ClientError> {
        if api_key.trim().is_empty() || model.trim().is_empty() {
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
            api_key: api_key.to_owned(),
            model: model.to_owned(),
            agent,
            config,
        })
    }

    pub fn complete(
        &self,
        messages: &[Message],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<String, ProviderError> {
        let payload = payload(&self.model, messages);
        let response = self
            .agent
            .post(&format!("{BASE_URL}/chat/completions"))
            .header("Authorization", &format!("Bearer {}", self.api_key))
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

fn payload(model: &str, messages: &[Message]) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "stream": true,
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
    let request = payload(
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
