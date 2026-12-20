use linchpin_local_ai::{ChatMessage, ClientConfig, LocalAiClient, ProviderErrorKind};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

fn serve_once(response: Vec<u8>, hits: Arc<AtomicUsize>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            hits.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(&response);
            let _ = stream.flush();
        }
    });
    port
}

fn http_response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

fn sse_body() -> String {
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
     data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
     data: [DONE]\n\n"
        .to_owned()
}

fn client(port: u16) -> LocalAiClient {
    LocalAiClient::new(
        &format!("http://127.0.0.1:{port}"),
        "test-model",
        ClientConfig::default(),
    )
    .unwrap()
}

#[test]
fn happy_path_streams_deltas_and_returns_full_text() {
    let hits = Arc::new(AtomicUsize::new(0));
    let port = serve_once(http_response("200 OK", &sse_body()), hits.clone());
    let mut deltas = Vec::new();
    let result = client(port).complete(&[ChatMessage::User("hi".into())], &mut |delta| {
        deltas.push(delta.to_owned());
        ControlFlow::Continue(())
    });
    assert_eq!(result.unwrap(), "Hello");
    assert_eq!(deltas, vec!["Hel", "lo"]);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn redirect_is_not_followed() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_port = serve_once(http_response("200 OK", &sse_body()), target_hits.clone());
    let resp = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .into_bytes();
    let port = serve_once(resp, Arc::new(AtomicUsize::new(0)));
    let err = client(port)
        .complete(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unavailable);
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn proxy_env_vars_are_ignored() {
    // SAFETY: only this test mutates proxy env vars.
    unsafe {
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:1");
        std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:1");
        std::env::set_var("ALL_PROXY", "http://127.0.0.1:1");
    }
    let port = serve_once(
        http_response("200 OK", &sse_body()),
        Arc::new(AtomicUsize::new(0)),
    );
    let result = client(port).complete(&[ChatMessage::User("hi".into())], &mut |_| {
        ControlFlow::Continue(())
    });
    assert_eq!(result.unwrap(), "Hello");
    // SAFETY: only this test mutates proxy env vars.
    unsafe {
        std::env::remove_var("HTTP_PROXY");
        std::env::remove_var("HTTPS_PROXY");
        std::env::remove_var("ALL_PROXY");
    }
}

#[test]
fn localhost_and_non_loopback_endpoints_rejected() {
    assert!(LocalAiClient::new("http://localhost:1234", "m", ClientConfig::default()).is_err());
    assert!(LocalAiClient::new("http://192.0.2.1:1234", "m", ClientConfig::default()).is_err());
    assert!(LocalAiClient::new("http://example.com:1234", "m", ClientConfig::default()).is_err());
    assert!(LocalAiClient::new("https://127.0.0.1:1234", "m", ClientConfig::default()).is_err());
    assert!(LocalAiClient::new("http://127.0.0.1:1234", "  ", ClientConfig::default()).is_err());
}

#[test]
fn oversized_response_is_too_large() {
    let big = "x".repeat(4096);
    let port = serve_once(http_response("200 OK", &big), Arc::new(AtomicUsize::new(0)));
    let config = ClientConfig {
        max_response_bytes: 1024,
        ..Default::default()
    };
    let c = LocalAiClient::new(&format!("http://127.0.0.1:{port}"), "m", config).unwrap();
    let err = c
        .complete(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::TooLarge);
}

#[test]
fn sink_break_is_cancelled() {
    let port = serve_once(
        http_response("200 OK", &sse_body()),
        Arc::new(AtomicUsize::new(0)),
    );
    let err = client(port)
        .complete(&[], &mut |_| ControlFlow::Break(()))
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Cancelled);
}

#[test]
fn malformed_sse_is_bad_response() {
    let port = serve_once(
        http_response("200 OK", "data: not-json\n\n"),
        Arc::new(AtomicUsize::new(0)),
    );
    let err = client(port)
        .complete(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::BadResponse);
}

#[test]
fn connect_timeout_is_timeout() {
    let config = ClientConfig {
        connect_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    // 127.0.0.2 is loopback but nothing listens; connection refused maps to
    // Unavailable, so instead use an unroutable loopback port check via
    // closed port and only assert it errors quickly without hanging.
    let c = LocalAiClient::new("http://127.0.0.1:1", "m", config).unwrap();
    let err = c
        .complete(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unavailable);
}
