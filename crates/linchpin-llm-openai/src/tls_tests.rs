//! HTTPS tests against a local TLS server.
//!
//! These are unit tests, not part of `tests/it`: trusting the TEST ONLY CA
//! goes through a private constructor, so no public API can change trust.

use super::OpenAiClient;
use linchpin_llm::{ClientConfig, Message, ProviderError, ProviderErrorKind};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../tests/fixtures/", $name)).as_slice()
    };
}

#[derive(Clone, Copy)]
struct ServerCert(&'static [u8], &'static [u8]);

const LOCALHOST: ServerCert = ServerCert(
    fixture!("test-only-localhost.cert.der"),
    fixture!("test-only-localhost.key.der"),
);
const WRONG_NAME: ServerCert = ServerCert(
    fixture!("test-only-wrong-name.cert.der"),
    fixture!("test-only-wrong-name.key.der"),
);

const OK_RESPONSE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
    Connection: close\r\n\r\n\
    data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// Serve one TLS connection. The receiver gets the decrypted request, which
/// is empty when the handshake failed.
fn serve_tls(cert: ServerCert, response: String) -> (u16, Receiver<String>) {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(cert.0)],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.1)),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = channel();
    thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        let mut stream = rustls::StreamOwned::new(connection, socket);
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        while !is_complete(&request) {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => request.extend_from_slice(&chunk[..n]),
            }
        }
        if !request.is_empty() {
            let _ = stream.write_all(response.as_bytes());
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
        let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
    });
    (port, rx)
}

fn is_complete(request: &[u8]) -> bool {
    let text = String::from_utf8_lossy(request).to_lowercase();
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    head.lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|len| body.len() >= len)
}

fn config() -> ClientConfig {
    ClientConfig {
        read_timeout: Duration::from_secs(5),
        ..Default::default()
    }
}

/// A client that trusts only the TEST ONLY CA.
fn trusting_client(base_url: &str, api_key: Option<&str>) -> OpenAiClient {
    let ca = Certificate::from_der(fixture!("test-only-ca.cert.der"));
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::Specific(Arc::new(vec![ca])))
        .build();
    OpenAiClient::https_with_tls(base_url, api_key, "test-model", config(), tls).unwrap()
}

fn complete(client: &OpenAiClient) -> Result<String, ProviderError> {
    client.complete(&[Message::User("synthetic".into())], &mut |_| {
        ControlFlow::Continue(())
    })
}

#[test]
fn https_sends_the_key_as_a_bearer_token_under_the_path_prefix() {
    let (port, request) = serve_tls(LOCALHOST, OK_RESPONSE.into());
    let client = trusting_client(
        &format!("https://127.0.0.1:{port}/openai/"),
        Some("sk-test"),
    );
    assert_eq!(complete(&client).unwrap(), "hi");
    let request = request.recv().unwrap();
    assert!(request.starts_with("POST /openai/v1/chat/completions HTTP/1.1\r\n"));
    assert!(
        request
            .to_lowercase()
            .contains("\r\nauthorization: bearer sk-test\r\n")
    );
}

#[test]
fn https_without_a_key_sends_no_authorization_header() {
    let (port, request) = serve_tls(LOCALHOST, OK_RESPONSE.into());
    let client = trusting_client(&format!("https://localhost:{port}"), None);
    assert_eq!(complete(&client).unwrap(), "hi");
    let request = request.recv().unwrap().to_lowercase();
    assert!(request.starts_with("post /v1/chat/completions "));
    assert!(!request.contains("authorization"));
}

#[test]
fn certificate_from_an_unknown_ca_is_refused() {
    let (port, request) = serve_tls(LOCALHOST, OK_RESPONSE.into());
    // The public constructor trusts only the public Mozilla roots.
    let client = OpenAiClient::with_https(
        &format!("https://127.0.0.1:{port}"),
        Some("sk-test"),
        "test-model",
        config(),
    )
    .unwrap();
    let err = complete(&client).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unavailable);
    assert!(!format!("{err} {err:?}").contains("sk-test"));
    assert_eq!(request.recv().unwrap(), "");
}

#[test]
fn certificate_for_another_name_is_refused() {
    let (port, request) = serve_tls(WRONG_NAME, OK_RESPONSE.into());
    let client = trusting_client(&format!("https://127.0.0.1:{port}"), Some("sk-test"));
    assert_eq!(
        complete(&client).unwrap_err().kind,
        ProviderErrorKind::Unavailable
    );
    assert_eq!(request.recv().unwrap(), "");
}

#[test]
fn https_redirect_is_not_followed() {
    for status in ["302 Found", "307 Temporary Redirect"] {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_port = target.local_addr().unwrap().port();
        for scheme in ["http", "https"] {
            let (port, _) = serve_tls(
                LOCALHOST,
                format!(
                    "HTTP/1.1 {status}\r\nLocation: {scheme}://127.0.0.1:{target_port}/\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                ),
            );
            let client = trusting_client(&format!("https://127.0.0.1:{port}"), Some("sk-test"));
            assert_eq!(
                complete(&client).unwrap_err().kind,
                ProviderErrorKind::Unavailable
            );
            assert!(target.accept().is_err(), "{status} to {scheme} followed");
        }
    }
}
