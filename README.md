# linchpin-libs

Shared Rust crates for Linchpin apps (`lawyerlabs/linchpin-client`).

- Holds reusable code only: parsers, codecs, protocols, widgets. App-specific policy stays in the app.
- Crates live in `crates/<name>` and inherit `version`, `edition`, `license` and `repository` from the workspace.
- Depends on `storytold/craft-libs` like any consumer. This repo is not a fork and does not patch upstream.
- Apps pin this repo at one `rev` merged on `main`. A `rev` move is its own PR.

## Licence

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
