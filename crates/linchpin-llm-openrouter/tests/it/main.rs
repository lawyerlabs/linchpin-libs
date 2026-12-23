use linchpin_llm::{ClientConfig, Message, ProviderErrorKind};
use linchpin_llm_openrouter::OpenRouterClient;
use std::ops::ControlFlow;
use std::time::Duration;

fn config() -> ClientConfig {
    ClientConfig {
        connect_timeout: Duration::from_millis(200),
        read_timeout: Duration::from_secs(1),
        max_response_bytes: 1024 * 1024,
    }
}

#[test]
fn empty_key_or_model_rejected() {
    assert!(OpenRouterClient::new("", "m", config()).is_err());
    assert!(OpenRouterClient::new("  ", "m", config()).is_err());
    assert!(OpenRouterClient::new("k", "", config()).is_err());
    assert!(OpenRouterClient::new("k", "  ", config()).is_err());
    assert!(OpenRouterClient::new("k", "openai/gpt-4o-mini", config()).is_ok());
}

#[test]
fn unreachable_endpoint_is_unavailable_not_panic() {
    // Fixed HTTPS base; short timeout keeps this fast. Any network failure
    // maps to Unavailable, never to a leaked key/host in the error.
    let client = OpenRouterClient::new("test-key", "openai/gpt-4o-mini", config()).unwrap();
    let result = client.complete(&[Message::User("hi".to_string())], &mut |_| {
        ControlFlow::Continue(())
    });
    match result {
        Err(e) => assert_eq!(e.kind, ProviderErrorKind::Unavailable),
        Ok(_) => panic!("unexpected success without credentials"),
    }
}
