# Attribution

`linchpin-llm` has no dependencies. Its provider crates,
`linchpin-llm-openai` and `linchpin-llm-openrouter`, use:

- `ureq` 3 (MIT OR Apache-2.0): HTTP client. `linchpin-llm-openrouter` also
  enables its `rustls` feature for HTTPS.
- `serde_json` 1 (MIT OR Apache-2.0): JSON encoding and decoding.

The providers are implemented from scratch against the OpenAI-compatible
chat-completions shape. No upstream provider crate code is used.
