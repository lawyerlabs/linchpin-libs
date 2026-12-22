# Third-party attribution — `linchpin-stt`

This file records the third-party crates linked into `linchpin-stt`,
satisfying the dependency-licence rule in the repository `AGENTS.md`
(rule 9). All entries are permissive licences; no GPL, LGPL or AGPL
crate is used. Model weights are supplied by the caller at run time as
file paths; they are never downloaded, bundled or committed.

## Direct dependencies (feature-gated; default features off)

| Crate | Version | Licence | Source | Role |
|---|---|---|---|---|
| `whisper-rs` | =0.16.0 | Unlicense | crates.io (`license: Unlicense`); upstream `tazz4843/whisper-rs` `LICENSE` | Rust bindings to whisper.cpp (feature `whisper-rs`) |
| whisper.cpp (via `whisper-rs-sys`) | bundled by whisper-rs | MIT | `ggerganov/whisper.cpp` `LICENSE` | C++ inference engine (feature `whisper-rs`) |
| `candle-core` (`candle`) | =0.11.1 | MIT OR Apache-2.0 | `huggingface/candle` `LICENSE-MIT` / `LICENSE-APACHE` | Tensor runtime (feature `candle`) |
| `candle-nn` | =0.11.1 | MIT OR Apache-2.0 | `huggingface/candle` | Neural-network layers (feature `candle`) |
| `candle-transformers` | =0.11.1 | MIT OR Apache-2.0 | `huggingface/candle` | Whisper model definition (feature `candle`) |
| `tokenizers` | =0.22 | Apache-2.0 | `huggingface/tokenizers` | Whisper tokenizer (feature `candle`) |
| `byteorder` | =1 | MIT OR Apache-2.0 | crates.io | Mel-filter table decoding (feature `candle`) |
| `rand` | =0.9 | MIT OR Apache-2.0 | crates.io | Transitive of candle stack (feature `candle`) |
| `serde_json` | 1 | MIT OR Apache-2.0 | crates.io | Config parsing (feature `candle`) |

## Model weights (caller-supplied, not bundled)

| Weights | Licence | Source |
|---|---|---|
| OpenAI Whisper safetensors (`openai/whisper-*`) | Apache-2.0 | Hugging Face model cards |
| ggml-converted Whisper weights (e.g. `ggml-tiny.bin`) | MIT | ggml-org model card on Hugging Face |

## Data file

| File | Provenance |
|---|---|
| `src/melfilters.bytes` | Whisper mel-filterbank table (80 bins), standard Whisper constants; sha256 `85818f156f7e189453901a515e4726d270d307f976e161cf9403e8caab405498`. Ported from `lawyerlabs/linchpin-client` PR #162 (`feat/capture-stt`), where it was generated from the Whisper mel filterbank definition. |
