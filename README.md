# linchpin-libs

Shared Rust crates for Linchpin apps (`lawyerlabs/linchpin-client`).

- Holds reusable code only: parsers, protocols, contracts and model clients. App-specific policy stays in the app.
- Crates live in `crates/<name>` and inherit `version`, `edition`, `license` and `repository` from the workspace.
- Apps pin this repo at one `rev` merged on `main`. A `rev` move is its own PR.

## Crates

| Crate | Purpose |
|---|---|
| [`csv-record`](crates/csv-record) | Strict, bounded CSV parser that returns physical line ranges. |
| [`doc-convert`](crates/doc-convert) | Offline PDF and DOCX to Markdown conversion, with layout regions. OCR is an optional feature. |
| [`linchpin-content-line`](crates/linchpin-content-line) | Syntax parser for iCalendar and vCard content lines. |
| [`linchpin-html`](crates/linchpin-html) | Unstyled chat controls, messages, citations and artifacts. Hosts supply CSS and actions. |
| [`linchpin-editor`](crates/linchpin-editor) | Rich-text editor: toolbar, self-hosted browser script, HTML cleaning, email HTML and plain text. |
| [`linchpin-chat`](crates/linchpin-chat) | Scoped retries, guarded evidence, cancellation and model input budgets. |
| [`linchpin-guard`](crates/linchpin-guard) | Fail-closed pipeline that passes, rewrites or refuses AI requests before a model call. |
| [`linchpin-llm`](crates/linchpin-llm) | Shared request, response and error types for LLM providers. |
| [`linchpin-llm-openai`](crates/linchpin-llm-openai) | OpenAI-compatible client. Plain HTTP to loopback only; verified HTTPS, with an optional API key, to any host. |
| [`linchpin-llm-openrouter`](crates/linchpin-llm-openrouter) | Cloud client for OpenRouter over HTTPS, with an API key. |
| [`linchpin-mcp-access`](crates/linchpin-mcp-access) | Fail-closed decision core for MCP session admission. |
| [`linchpin-mcp-client`](crates/mcp-client) | I/O-free core of an outbound MCP client. The app supplies the transport. |
| [`linchpin-plugin-contract`](crates/linchpin-plugin-contract) | Shared wire types, signed first-party app identities, placement and manifest approval. |
| [`linchpin-sealed-store`](crates/linchpin-sealed-store) | Authenticated record encryption with optional Unix key files, locking and atomic writes. |
| [`linchpin-stt`](crates/linchpin-stt) | Local batch transcription. Both model backends are optional features. |
| [`msg-evidence`](crates/msg-evidence) | Experimental, bounded inventory of `.msg` files. |
| [`xlsx-cells`](crates/xlsx-cells) | Bounded XLSX cell reader. It does not extract a complete workbook. |

## Licence

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
