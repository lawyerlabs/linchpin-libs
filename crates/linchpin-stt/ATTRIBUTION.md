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

## Local, default-off WebM candidate

| Crate | Version | Licence | Source | Role |
|---|---|---|---|---|
| `webm-iterable` and `ebml-iterable` | =0.7.1 | MIT | https://github.com/austinleroy/webm-iterable | WebM tags, blocks and signed discard padding |
| `opus-rs` | Git commit `9a0bf4246f8f3a912ec0694fa0e0cd383881c851` | BSD-3-Clause | https://github.com/restsend/opus-rs/pull/119 | Pure-Rust Opus packet decoding |
| `fearless_simd` | =1.4.0 in lockfile | Apache-2.0 OR MIT | crates.io | Transitive of `opus-rs` |
| `hound` | =3.5.1 | Apache-2.0 | https://github.com/ruuda/hound | Canonical PCM16 WAV writing |

The dependency tree was checked with `cargo tree -p linchpin-stt --features webm
-e normal,build --format '{p} {l}'`. The owner
approved the `opus-rs` and `webm-iterable` dependencies on 2026-12-23.

## Model weights (caller-supplied, not bundled)

| Weights | Licence | Source |
|---|---|---|
| OpenAI Whisper safetensors (`openai/whisper-*`) | Apache-2.0 | Hugging Face model cards |
| ggml-converted Whisper weights (e.g. `ggml-tiny.bin`) | MIT | ggml-org model card on Hugging Face |

## Data file

| File | Provenance |
|---|---|
| `src/melfilters.bytes` | Whisper mel-filterbank table (80 bins), standard Whisper constants; sha256 `85818f156f7e189453901a515e4726d270d307f976e161cf9403e8caab405498`. Ported from `lawyerlabs/linchpin-client` PR #162 (`feat/capture-stt`), where it was generated from the Whisper mel filterbank definition. |
| `tests/fixtures/padded-tone.webm` | Synthetic 440 Hz, 100 ms mono sine generated with `ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.1 -c:a libopus -frame_duration 20 padded-tone.webm`. SHA-256 `554bb4dfabf0ff989acc5a4eab0e30cc5248079b31508a0df4b45de9630eb17c`. |
