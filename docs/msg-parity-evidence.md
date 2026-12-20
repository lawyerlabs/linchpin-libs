# .msg raw inventory — current state

Status: bounded raw-inventory crate `crates/msg-evidence` only.
No `.eml` parity, decoding, or production claim. No evidence-grade
claim beyond what the checks below actually do.

## What the crate does

- Enumerates CFB entries (path, kind, stream length) via `cfb`
  `open_strict`/`walk`.
- Parses `__properties_version1.0` streams for the root and for
  direct-root-child recipient/attachment storages only
  (`/__recip_version1.0_#<8 hex>`, `/__attach_version1.0_#<8 hex>`);
  headers 32 (root) / 8 (recipient, attachment). Nested, embedded,
  or malformed owners are rejected.
- Flags are raw only: 0x00000002 is PROPATTR_READABLE per MS-OXMSG
  2.4.2.1; no live/deleted semantics are inferred. Duplicate property
  IDs per owner are rejected until their meaning is proven.
- Records occurrences as raw facts: owner, property id/type, flags,
  entry offset, logical stream path + offset/length within that
  stream, raw `declared_size`, raw `stream_len`, raw 8-byte inline
  value. Referenced value streams are probed for readability by consuming
  and discarding their bytes, under per-stream `max_stream_bytes` and
  cumulative `max_referenced_bytes` limits. No values are decoded.
- Supported stream-backed types: `0x001F`, `0x001E`, `0x0102`,
  `0x0048`. Object properties (`0x000D`) are rejected pending storage
  semantics. Fixed inline types: the
  MS-OXCDATA 2.11.1 types proven to fit 8 bytes —
  `0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x000A, 0x000B,
  0x0014, 0x0040`. Everything else, including multi-valued
  (`0x1000` bit) types, is rejected.
- `declared_size` and `stream_len` are exposed as raw values only.
  Their relationship is not checked or interpreted.
- `verify` is **regeneration, not independent source-span reading**:
  it re-hashes the input and regenerates the inventory under the
  caller-supplied limits, then compares field-for-field. The limits used
  for a previous inventory are not stored. It does not resolve
  physical file offsets or re-read cited spans independently.
  `checked_stream_slice` is a separate hash-bound, bounds-checked
  resolver for one stream slice. `resolve_occurrence` regenerates the
  inventory first and refuses forged or stale inventories before resolving
  an occurrence.
- No full `.msg` parity and no hostile-CFB qualification is claimed.

## Limitations (not established)

- Hostile-input resistance inside `cfb` (chain cycles, mini-stream
  bounds): not documented; only input/entry/stream/occurrence
  caps, `open_strict`, and per-stream read caps are enforced here.
- Property streams have per-stream and count limits, but no cumulative
  byte limit. Overlapping chains in malformed CFB inputs are unqualified.
- No date/timezone decoding, named-property mapping, multi-valued
  splitting, attachment-method semantics, verification of unreferenced
  streams, or `.eml` parity. Tests use synthetic fixtures
  only.

## Sources verified 2026-12-20 (public Microsoft specs)

- MS-OXMSG 2.1.3 (variable-length/stream-backed list), 2.4.1
  (property-stream headers), 2.4.2.1 (flags) and 2.4.2.2 (Size semantics).
- MS-OXCDATA 2.11.1 (property-type widths/values).

## Checks

Run and reported in the implementing change; see crate tests in
`crates/msg-evidence/tests/it/main.rs`.
