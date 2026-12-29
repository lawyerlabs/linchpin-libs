use linchpin_llm::ClientConfig;
use linchpin_llm_openrouter::OpenRouterClient;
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
