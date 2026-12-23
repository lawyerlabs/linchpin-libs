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

## Scoped licence exception: Symphonia (feature `webm` only)

The repository allowlist (see `crates/doc-convert/ATTRIBUTION.md`) is
permissive-only. The owner explicitly approved the **unmodified**
Symphonia 0.6.1, `default-features = false` with the `mkv` feature only,
for Capture's shared WebM/Opus decoder in `linchpin-stt` (feature `webm`,
off by default). This is a scoped exception for that one use; it is **not**
a blanket MPL-2.0 allowance and does not authorise Symphonia elsewhere or
with any other feature. Symphonia 0.6.1 ships no Opus codec, so it is used
for Matroska/WebM demultiplexing only; Opus packets are decoded by
`opus-rs` in this local trial. The enabled tree was audited with `cargo tree -p linchpin-stt
--features webm -e normal --format '{p}||{l}||{r}'`: the only MPL-2.0
crates are the Symphonia family (`symphonia-core`, `symphonia-common`,
`symphonia-metadata`, `symphonia-format-mkv`); every other transitive
crate is permissive (MIT, Apache-2.0, Zlib, Unicode-3.0 combinations).
No further exception was required.

| Crate | Version | Licence | Source | Role |
|---|---|---|---|---|
| `symphonia` | =0.6.1 | MPL-2.0 (scoped exception above) | https://github.com/pdeljanov/symphonia | WebM/Matroska demuxing, `mkv` feature only (feature `webm`) |
| `symphonia-core` / `symphonia-common` / `symphonia-metadata` / `symphonia-format-mkv` | =0.6.1 | MPL-2.0 (same scoped exception) | Symphonia workspace | Transitive of `symphonia` `mkv` feature |
| `opus-rs` | =0.1.42 | BSD-3-Clause | https://github.com/restsend/opus-rs | Pure-Rust Opus packet decoding (local `webm` trial) |
| `hound` | =3.5.1 | Apache-2.0 | https://github.com/ruuda/hound | Canonical PCM16 WAV writing (feature `webm`) |

## Model weights (caller-supplied, not bundled)

| Weights | Licence | Source |
|---|---|---|
| OpenAI Whisper safetensors (`openai/whisper-*`) | Apache-2.0 | Hugging Face model cards |
| ggml-converted Whisper weights (e.g. `ggml-tiny.bin`) | MIT | ggml-org model card on Hugging Face |

## Data file

| File | Provenance |
|---|---|
| `src/melfilters.bytes` | Whisper mel-filterbank table (80 bins), standard Whisper constants; sha256 `85818f156f7e189453901a515e4726d270d307f976e161cf9403e8caab405498`. Ported from `lawyerlabs/linchpin-client` PR #162 (`feat/capture-stt`), where it was generated from the Whisper mel filterbank definition. |

The exact discard-padding check uses a local patch to `symphonia-format-mkv`. The existing licence exception covers the unmodified demux dependency.
