# Attribution

`linchpin-llm` has no dependencies. Its provider crates,
`linchpin-llm-openai` and `linchpin-llm-openrouter`, use:

- `ureq` 3 (MIT OR Apache-2.0): HTTP client. Both enable its `rustls` feature
  for HTTPS. The TLS crates and their licences are listed in
  [`NOTICE`](../../NOTICE).
- `serde_json` 1 (MIT OR Apache-2.0): JSON encoding and decoding.
- `rustls` 0.23 (Apache-2.0 OR ISC OR MIT): tests of `linchpin-llm-openai`
  only, for the local TLS server.

The providers are implemented from scratch against the OpenAI-compatible
chat-completions shape. No upstream provider crate code is used.
