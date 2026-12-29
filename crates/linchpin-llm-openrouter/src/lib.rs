//! OpenRouter provider for `linchpin-llm`.
//!
//! Cloud-only: fixed HTTPS endpoint at `https://openrouter.ai/api/v1`,
//! API-key authenticated. There is no local or loopback mode; importing
//! this crate is a deliberate cloud choice. Redirects are disabled,
//! timeouts are finite, the response body is capped, and errors carry no
//! key, host, or content text.

#![forbid(unsafe_code)]

use linchpin_llm::{ClientConfig, ClientError, Message, ProviderError};
use linchpin_llm_openai::OpenAiClient;
use std::ops::ControlFlow;

pub struct OpenRouterClient(OpenAiClient);

impl OpenRouterClient {
    pub fn new(api_key: &str, model: &str, config: ClientConfig) -> Result<Self, ClientError> {
        OpenAiClient::with_https("https://openrouter.ai/api", Some(api_key), model, config)
            .map(Self)
            .map_err(|_| ClientError)
    }

    pub fn complete(
        &self,
        messages: &[Message],
        sink: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<String, ProviderError> {
        self.0.complete(messages, sink)
    }
}

#[test]
fn prior_reply_keeps_its_role_when_serialized() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    // Only this test constructs the private wrapper around a loopback fake.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let fake = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut length = None;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).unwrap();
        reader.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\ndata: [DONE]\n\n").unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    });
    let client =
        OpenRouterClient(OpenAiClient::new(&address, "sample", ClientConfig::default()).unwrap());
    let reply = client
        .complete(
            &[
                Message::User("first".into()),
                Message::Assistant("reply".into()),
                Message::User("next".into()),
            ],
            &mut |_| ControlFlow::Continue(()),
        )
        .unwrap();
    assert_eq!(reply, "done");
    assert_eq!(
        fake.join().unwrap()["messages"],
        serde_json::json!([
            {"role":"user","content":"first"},
            {"role":"assistant","content":"reply"},
            {"role":"user","content":"next"}
        ])
    );
}

#[test]
fn unreachable_endpoint_is_unavailable_not_panic() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let client =
        OpenRouterClient(OpenAiClient::new(&address, "sample", ClientConfig::default()).unwrap());
    let server = std::thread::spawn(move || {
        let (connection, _) = listener.accept().unwrap();
        drop(connection);
    });
    let error = client
        .complete(&[Message::User("hi".into())], &mut |_| {
            ControlFlow::Continue(())
        })
        .unwrap_err();
    server.join().unwrap();
    assert_eq!(error.kind, linchpin_llm::ProviderErrorKind::Unavailable);
}
