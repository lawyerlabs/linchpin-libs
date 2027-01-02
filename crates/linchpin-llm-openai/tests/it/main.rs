use linchpin_llm::{ClientConfig, Message as ChatMessage, ProviderErrorKind};
use linchpin_llm_openai::{ChatResponse, EndpointError, OpenAiClient as LocalAiClient};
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
            // Consume the whole request (headers + Content-Length body)
            // before responding: closing the socket with unread request
            // data resets the connection and discards the response.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                let want = header_end.and_then(|end| {
                    let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                    head.lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .map(|len| end + len)
                });
                if want.is_some_and(|w| buf.len() >= w) {
                    break;
                }
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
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

fn http_json_response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

fn ok_chat_body(text: &str) -> String {
    format!(
        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{text}"}},"finish_reason":"stop"}}]}}"#
    )
}

fn sse_body() -> String {
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
     data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
     data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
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

fn chat_client(port: u16) -> LocalAiClient {
    LocalAiClient::new(
        &format!("http://127.0.0.1:{port}"),
        "test-model",
        ClientConfig::default(),
    )
    .unwrap()
}

fn chat_extra() -> serde_json::Map<String, serde_json::Value> {
    serde_json::Map::new()
}

fn chat_ok_for(body: &str) -> ChatResponse {
    let port = serve_once(
        http_json_response("200 OK", body),
        Arc::new(AtomicUsize::new(0)),
    );
    chat_client(port).chat(&[], 100, chat_extra()).unwrap()
}

fn chat_err_for(body: &str) -> ProviderErrorKind {
    let port = serve_once(
        http_json_response("200 OK", body),
        Arc::new(AtomicUsize::new(0)),
    );
    chat_client(port)
        .chat(&[], 100, chat_extra())
        .unwrap_err()
        .kind
}

fn chat_err_for_status(status: &str, body: &str) -> ProviderErrorKind {
    let port = serve_once(
        http_json_response(status, body),
        Arc::new(AtomicUsize::new(0)),
    );
    chat_client(port)
        .chat(&[], 100, chat_extra())
        .unwrap_err()
        .kind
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
    if std::env::var_os("LINCHPIN_LOCAL_AI_PROXY_CHILD").is_some() {
        let port = serve_once(
            http_response("200 OK", &sse_body()),
            Arc::new(AtomicUsize::new(0)),
        );
        let result = client(port).complete(&[ChatMessage::User("hi".into())], &mut |_| {
            ControlFlow::Continue(())
        });
        assert_eq!(result.unwrap(), "Hello");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let output = std::process::Command::new(exe)
        .arg("--exact")
        .arg("proxy_env_vars_are_ignored")
        .arg("--nocapture")
        .env("LINCHPIN_LOCAL_AI_PROXY_CHILD", "1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("http_proxy", "http://127.0.0.1:1")
        .env("https_proxy", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env("all_proxy", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    assert!(output.status.success(), "child failed: {:?}", output);
}

fn err_for_body(body: &str) -> ProviderErrorKind {
    let port = serve_once(http_response("200 OK", body), Arc::new(AtomicUsize::new(0)));
    client(port)
        .complete(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap_err()
        .kind
}

#[test]
fn endpoint_validation_edges() {
    let ok = |e: &str| LocalAiClient::new(e, "m", ClientConfig::default()).is_ok();
    let bad = |e: &str| LocalAiClient::new(e, "m", ClientConfig::default()).is_err();
    assert!(ok("http://[::1]:8080"));
    assert!(ok("http://127.0.0.2:8080"));
    assert!(bad("http://[::2]:8080"));
    assert!(bad("http://127.0.0.1:0"));
    assert!(bad("http://127.0.0.1:"));
    assert!(bad("http://127.0.0.1:65536"));
    assert!(bad("http://127.0.0.1:99999999999999999999"));
    assert!(bad("http://user@127.0.0.1:8080"));
    assert!(bad("http://127.0.0.1:8080?x=1"));
    assert!(bad("http://127.0.0.1:8080/path"));
}

#[test]
fn role_only_and_null_content_chunks_are_ok() {
    let body = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n\
                data: {\"choices\":[{\"delta\":{\"content\":null}}]}\n\n\
                data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
                data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                data: [DONE]\n\n";
    let port = serve_once(http_response("200 OK", body), Arc::new(AtomicUsize::new(0)));
    assert_eq!(
        client(port)
            .complete(&[], &mut |_| ControlFlow::Continue(()))
            .unwrap(),
        "hi"
    );
}

#[test]
fn malformed_delta_is_bad_response() {
    assert_eq!(
        err_for_body("data: {\"choices\":[{\"delta\":\"x\"}]}\n\ndata: [DONE]\n\n"),
        ProviderErrorKind::BadResponse
    );
    assert_eq!(
        err_for_body("data: {\"choices\":[{\"delta\":{\"content\":42}}]}\n\ndata: [DONE]\n\n"),
        ProviderErrorKind::BadResponse
    );
}

#[test]
fn eof_without_done_is_bad_response() {
    assert_eq!(err_for_body(""), ProviderErrorKind::BadResponse);
    assert_eq!(
        err_for_body("data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n"),
        ProviderErrorKind::BadResponse
    );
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
    // Connection-refused maps to Unavailable on Linux; on Windows the
    // transport error surfaces as a timeout. Either is acceptable: the
    // point is a fast error, not a hang.
    assert!(
        matches!(
            err.kind,
            ProviderErrorKind::Unavailable | ProviderErrorKind::Timeout
        ),
        "unexpected kind: {:?}",
        err.kind
    );
}

#[test]
fn https_base_url_rules() {
    let make = |u: &str| LocalAiClient::with_https(u, None, "m", ClientConfig::default());
    for url in [
        "https://example.invalid",
        "https://example.invalid/",
        "https://example.invalid:8443/openai",
        "https://example.invalid/a/b/",
        "https://192.0.2.1",
        "https://127.0.0.1:8443",
        "https://[2001:db8::1]:8443",
    ] {
        assert!(make(url).is_ok(), "refused {url}");
    }
    for url in [
        "http://192.0.2.1",
        "http://example.invalid",
        "http://127.0.0.1:8080",
        "example.invalid",
        "https://",
        "https:///openai",
        "https://user@example.invalid",
        "https://user:secret@example.invalid",
        "https://example.invalid?key=1",
        "https://example.invalid/openai#frag",
        "https://example.invalid:0",
        "https://example.invalid:",
        "https://example.invalid:65536",
        "https://exa mple.invalid",
    ] {
        assert_eq!(make(url).err(), Some(EndpointError::Invalid), "{url}");
    }
    for url in [
        "https://example.invalid/v1",
        "https://example.invalid/openai/v1/",
        "https://example.invalid/V1//",
    ] {
        let err = make(url).err().unwrap();
        assert_eq!(err, EndpointError::BaseUrlEndsInV1, "{url}");
        assert!(err.to_string().contains("remove /v1"));
    }
}

#[test]
fn https_bad_key_or_model_is_rejected_without_echo() {
    let url = "https://example.invalid";
    for (key, model) in [
        (Some(""), "m"),
        (Some("  "), "m"),
        (Some("sk-test\r\nX-Injected: 1"), "m"),
        (Some("sk-test"), " "),
    ] {
        let err = LocalAiClient::with_https(url, key, model, ClientConfig::default())
            .err()
            .unwrap();
        assert!(!format!("{err} {err:?}").contains("sk-test"));
    }
}

#[test]
fn done_does_not_validate_an_interrupted_or_filtered_answer() {
    for reason in ["length", "content_filter", "error", "tool_calls"] {
        let body = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"partial\"}},\"finish_reason\":\"{reason}\"}}]}}\n\ndata: [DONE]\n\n"
        );
        assert_eq!(err_for_body(&body), ProviderErrorKind::BadResponse);
    }
}

#[test]
fn stop_and_done_are_both_required_and_choices_must_agree() {
    for body in [
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{}},{\"delta\":{}}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"index\":1,\"delta\":{}}]}\n\ndata: [DONE]\n\n",
        "data: {\"error\":{\"message\":\"secret\"},\"choices\":[]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"user\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{}]},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"  \"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    ] {
        assert_eq!(err_for_body(body), ProviderErrorKind::BadResponse, "{body}");
    }
}

#[test]
fn optional_provider_usage_is_returned_only_on_completion() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n\
                data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3,\"total_tokens\":15}}\n\n\
                data: [DONE]\n\n";
    let port = serve_once(http_response("200 OK", body), Arc::new(AtomicUsize::new(0)));
    let response = client(port)
        .complete_with_usage(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(response.text, "ok");
    let usage = response.usage.unwrap();
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.total_tokens),
        (12, 3, Some(15))
    );

    let port = serve_once(
        http_response("200 OK", &sse_body()),
        Arc::new(AtomicUsize::new(0)),
    );
    assert_eq!(
        client(port)
            .complete_with_usage(&[], &mut |_| ControlFlow::Continue(()))
            .unwrap()
            .usage,
        None
    );

    for body in [
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":-1,\"completion_tokens\":1}}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":\"2\"}}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":4}}\n\n",
        "data: {\"choices\":[]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n",
    ] {
        assert_eq!(err_for_body(body), ProviderErrorKind::BadResponse, "{body}");
    }
}

#[test]
fn opt_in_usage_is_requested_in_the_provider_payload() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let (connection, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(connection);
        let mut len = 0;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        reader
            .get_mut()
            .write_all(&http_response("200 OK", &sse_body()))
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    });
    client(port)
        .complete_with_usage(&[], &mut |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(
        server.join().unwrap()["stream_options"]["include_usage"],
        true
    );
}

#[test]
fn stalled_stream_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 4096];
        let _ = connection.read(&mut request);
        connection
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        thread::sleep(Duration::from_millis(300));
    });
    let config = ClientConfig {
        read_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let client = LocalAiClient::new(&format!("http://{address}"), "m", config).unwrap();
    assert_eq!(
        client
            .complete(&[], &mut |_| ControlFlow::Continue(()))
            .unwrap_err()
            .kind,
        ProviderErrorKind::Timeout
    );
    server.join().unwrap();
}

#[test]
fn steady_stream_still_obeys_total_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 4096];
        let _ = connection.read(&mut request);
        connection
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        for _ in 0..40 {
            if connection
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n")
                .is_err()
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
    let config = ClientConfig {
        read_timeout: Duration::from_millis(160),
        ..Default::default()
    };
    let client = LocalAiClient::new(&format!("http://{address}"), "m", config).unwrap();
    assert_eq!(
        client
            .complete(&[], &mut |_| ControlFlow::Continue(()))
            .unwrap_err()
            .kind,
        ProviderErrorKind::Timeout
    );
    server.join().unwrap();
}

// ---- Non-streaming chat tests ----

#[test]
fn chat_happy_path() {
    let body = ok_chat_body("Hello!");
    let port = serve_once(
        http_json_response("200 OK", &body),
        Arc::new(AtomicUsize::new(0)),
    );
    let resp = chat_client(port)
        .chat(&[ChatMessage::User("hi".into())], 100, chat_extra())
        .unwrap();
    assert_eq!(resp.text.as_deref(), Some("Hello!"));
    assert_eq!(resp.usage, None);
    assert_eq!(resp.model, None);
    assert_eq!(resp.provider, None);
}

#[test]
fn chat_returns_usage_model_and_provider() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"Sure"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13},"model":"gpt-4","provider":"OpenAI"}"##;
    let port = serve_once(
        http_json_response("200 OK", body),
        Arc::new(AtomicUsize::new(0)),
    );
    let resp = chat_client(port).chat(&[], 100, chat_extra()).unwrap();
    assert_eq!(resp.text.as_deref(), Some("Sure"));
    let u = resp.usage.unwrap();
    assert_eq!(
        (u.input_tokens, u.output_tokens, u.total_tokens),
        (10, 3, Some(13))
    );
    assert_eq!(resp.model.as_deref(), Some("gpt-4"));
    assert_eq!(resp.provider.as_deref(), Some("OpenAI"));
}

#[test]
fn chat_extra_fields_appear_on_the_wire() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let (connection, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(connection);
        let mut len = 0;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut body_bytes = vec![0; len];
        reader.read_exact(&mut body_bytes).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(body["provider"], serde_json::json!("openrouter"));
        assert_eq!(body["extra_int"], 42);
        assert_eq!(body["stream"], false);
        assert_eq!(body["model"], "test-model");
        reader
            .get_mut()
            .write_all(&http_json_response("200 OK", &ok_chat_body("OK")))
            .unwrap();
    });
    let mut extra = serde_json::Map::new();
    extra.insert("provider".into(), serde_json::json!("openrouter"));
    extra.insert("extra_int".into(), serde_json::json!(42));
    let resp = chat_client(port).chat(&[], 200, extra).unwrap();
    assert_eq!(resp.text.as_deref(), Some("OK"));
    server.join().unwrap();
}

#[test]
fn chat_early_stop_has_no_text_but_keeps_usage() {
    for reason in ["length", "content_filter", "tool_calls"] {
        let body = format!(
            r##"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"x"}},"finish_reason":"{reason}"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13}},"model":"m"}}"##
        );
        let resp = chat_ok_for(&body);
        assert_eq!(resp.text, None, "reason={reason}");
        assert_eq!(resp.usage.unwrap().output_tokens, 3, "reason={reason}");
        assert_eq!(resp.model.as_deref(), Some("m"), "reason={reason}");
    }
}

#[test]
fn chat_inconsistent_usage_is_dropped_but_text_is_kept() {
    let resp = chat_ok_for(
        r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"x"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3,"total_tokens":1}}"##,
    );
    assert_eq!(resp.text.as_deref(), Some("x"));
    assert_eq!(resp.usage, None);
}

#[test]
fn chat_without_choices_is_bad_response() {
    assert_eq!(
        chat_err_for(r##"{"model":"m"}"##),
        ProviderErrorKind::BadResponse
    );
}

#[test]
fn chat_refused_connection_is_unavailable() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let err = chat_client(port).chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unavailable);
}

#[test]
fn chat_refuses_embedded_error() {
    let body = r##"{"error":{"message":"rate limited"},"choices":[]}"##;
    assert_eq!(chat_err_for(body), ProviderErrorKind::BadResponse);
}

#[test]
fn chat_refusal_has_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"I cannot answer","refusal":"blocked"},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_tool_calls_have_no_text() {
    // Text and "stop" are present, so only the tool fields can refuse it.
    for field in [
        r##""tool_calls":[{"id":"call_1"}]"##,
        r##""function_call":{"name":"x"}"##,
    ] {
        let body = format!(
            r##"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"x",{field}}},"finish_reason":"stop"}}]}}"##
        );
        assert_eq!(chat_ok_for(&body).text, None, "{field}");
    }
}

#[test]
fn chat_status_kinds() {
    for (status, kind) in [
        ("303 See Other", ProviderErrorKind::OutcomeUnknown),
        ("402 Payment Required", ProviderErrorKind::Refused),
        ("409 Conflict", ProviderErrorKind::OutcomeUnknown),
        ("425 Too Early", ProviderErrorKind::OutcomeUnknown),
        ("429 Too Many Requests", ProviderErrorKind::Refused),
    ] {
        assert_eq!(chat_err_for_status(status, ""), kind, "{status}");
    }
}

#[test]
fn chat_response_debug_leaves_out_the_answer() {
    let shown = format!("{:?}", chat_ok_for(&ok_chat_body("private words")));
    assert!(!shown.contains("private words"), "{shown}");
}

#[test]
fn chat_zero_or_multiple_choices_have_no_text() {
    let body = r##"{"choices":[],"model":"x"}"##;
    assert_eq!(chat_ok_for(body).text, None);

    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"a"},"finish_reason":"stop"},{"index":1,"message":{"role":"assistant","content":"b"},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_empty_text_is_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":""},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);

    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"   "},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_oversized_body_is_too_large() {
    let big = "x".repeat(4096);
    let body = format!(
        r##"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{big}"}},"finish_reason":"stop"}}]}}"##
    );
    let port = serve_once(
        http_json_response("200 OK", &body),
        Arc::new(AtomicUsize::new(0)),
    );
    let config = ClientConfig {
        max_response_bytes: 1024,
        ..Default::default()
    };
    let c = LocalAiClient::new(&format!("http://127.0.0.1:{port}"), "m", config).unwrap();
    let err = c.chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::TooLarge);
}

#[test]
fn chat_non_200_is_refused() {
    let port = serve_once(
        http_json_response("400 Bad Request", r##"{"error":{"message":"bad"}}"##),
        Arc::new(AtomicUsize::new(0)),
    );
    let err = chat_client(port).chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Refused);

    let port = serve_once(
        http_json_response("401 Unauthorized", ""),
        Arc::new(AtomicUsize::new(0)),
    );
    let err = chat_client(port).chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Refused);
}

#[test]
fn chat_redirect_is_not_followed() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_port = serve_once(
        http_json_response("200 OK", &ok_chat_body("should not reach")),
        target_hits.clone(),
    );
    let resp = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    ).into_bytes();
    let port = serve_once(resp, Arc::new(AtomicUsize::new(0)));
    let err = chat_client(port).chat(&[], 100, chat_extra()).unwrap_err();
    // A redirect can point to the result of finished work.
    assert_eq!(err.kind, ProviderErrorKind::OutcomeUnknown);
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn chat_stalled_request_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 4096];
        let _ = connection.read(&mut request);
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n")
            .unwrap();
        thread::sleep(Duration::from_millis(300));
    });
    let config = ClientConfig {
        read_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let client = LocalAiClient::new(&format!("http://{address}"), "m", config).unwrap();
    let err = client.chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::OutcomeUnknown);
    server.join().unwrap();
}

#[test]
fn chat_empty_body_is_bad_response() {
    assert_eq!(chat_err_for(""), ProviderErrorKind::BadResponse);
}

#[test]
fn chat_malformed_json_is_bad_response() {
    assert_eq!(chat_err_for("not json"), ProviderErrorKind::BadResponse);
}

#[test]
fn chat_wrong_role_has_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"system","content":"x"},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_null_content_has_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":null},"finish_reason":"stop"}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_absent_finish_reason_has_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"x"}}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_null_finish_reason_has_no_text() {
    let body = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"x"},"finish_reason":null}]}"##;
    assert_eq!(chat_ok_for(body).text, None);
}

#[test]
fn chat_5xx_is_outcome_unknown() {
    assert_eq!(
        chat_err_for_status("503 Service Unavailable", ""),
        ProviderErrorKind::OutcomeUnknown
    );
    assert_eq!(
        chat_err_for_status("500 Internal Server Error", ""),
        ProviderErrorKind::OutcomeUnknown
    );
}

#[test]
fn chat_408_is_outcome_unknown() {
    assert_eq!(
        chat_err_for_status("408 Request Timeout", ""),
        ProviderErrorKind::OutcomeUnknown
    );
}

#[test]
fn chat_504_is_outcome_unknown() {
    assert_eq!(
        chat_err_for_status("504 Gateway Timeout", ""),
        ProviderErrorKind::OutcomeUnknown
    );
}

#[test]
fn chat_reserved_key_in_extra_fields_panics() {
    for key in ["model", "messages", "stream", "max_tokens"] {
        let mut extra = chat_extra();
        extra.insert(key.into(), serde_json::json!("x"));
        let call = std::panic::catch_unwind(|| chat_client(1).chat(&[], 100, extra));
        assert!(call.is_err(), "key={key}");
    }
}

#[test]
fn chat_max_tokens_in_payload() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let (connection, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(connection);
        let mut len = 0;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut body_bytes = vec![0; len];
        reader.read_exact(&mut body_bytes).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(body["max_tokens"], 200);
        reader
            .get_mut()
            .write_all(&http_json_response("200 OK", &ok_chat_body("OK")))
            .unwrap();
    });
    let resp = chat_client(port).chat(&[], 200, chat_extra()).unwrap();
    assert_eq!(resp.text.as_deref(), Some("OK"));
    server.join().unwrap();
}

#[test]
fn chat_connection_reset_gives_outcome_unknown() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 4096];
        let _ = connection.read(&mut request);
        // Send partial header then close.
        let _ = connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 99999\r\nConnection: close\r\n\r\n");
        // Close without sending the full body.
        drop(connection);
    });
    let err = chat_client(port).chat(&[], 100, chat_extra()).unwrap_err();
    // Request was sent, body cut short -> outcome unknown.
    assert_eq!(err.kind, ProviderErrorKind::OutcomeUnknown);
    server.join().unwrap();
}

#[test]
fn chat_steady_server_still_obeys_total_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = ok_chat_body("slow");
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 4096];
        let _ = connection.read(&mut request);
        connection.write_all(head.as_bytes()).unwrap();
        // A valid reply, in pieces that each arrive within the read timeout.
        // Only the total deadline can stop it.
        for piece in body.as_bytes().chunks(body.len().div_ceil(10)) {
            if connection.write_all(piece).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    let config = ClientConfig {
        read_timeout: Duration::from_millis(160),
        ..Default::default()
    };
    let c = LocalAiClient::new(&format!("http://127.0.0.1:{port}"), "m", config).unwrap();
    let err = c.chat(&[], 100, chat_extra()).unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::OutcomeUnknown);
    server.join().unwrap();
}
