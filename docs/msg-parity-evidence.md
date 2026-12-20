# .msg raw inventory — current state

Status: bounded raw-inventory crate `crates/msg-evidence` only.
No `.eml` parity or production claim. No evidence-grade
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
  cumulative `max_referenced_bytes` limits. The inventory does not decode values.
- Supported stream-backed types: `0x001F`, `0x001E`, `0x0102`,
  `0x0048`. Object properties (`0x000D`) are rejected pending storage
  semantics. Fixed inline types: the
  MS-OXCDATA 2.11.1 types proven to fit 8 bytes —
  `0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x000A, 0x000B,
  0x0014, 0x0040`. Everything else, including multi-valued
  (`0x1000` bit) types, is rejected.
- The inventory exposes `declared_size` and `stream_len` as raw values and
  does not check their relationship. The strict decoder checks it.
- `decode_ptyp_string` is a strict, single-occurrence subset: one verified
  `PtypString` (`0x001F`) occurrence only, resolved through
  `resolve_occurrence` (forged/stale inventories refused first). It
  requires `declared_size == stream length + 2`, a non-empty even-length
  UTF-16LE stream with a final NUL and at least one non-NUL character, and
  strictly decodes (no lossy replacement). Wrong types and all malformed
  forms above are errors. No message field semantics are inferred and no
  `.eml` parity is claimed for this or any other decoding.
- `verify` is **regeneration, not independent source-span reading**:
  it re-hashes the input and regenerates the inventory under the
  caller-supplied limits, then compares field-for-field. The limits used
  for a previous inventory are not stored. It does not resolve
  physical file offsets or re-read cited spans independently.
  `checked_stream_slice` is a separate hash-bound, bounds-checked
  resolver for one stream slice. `resolve_occurrence` regenerates the
  inventory first and refuses forged or stale inventories before resolving
  an occurrence.
- `recipient_properties` extracts, per direct-root recipient storage
  (one entry per storage, including zero-occurrence storages), raw
  `PidTagRecipientType` `0x0C15` (`PtypInteger32`, raw `u32` retained —
  1/2/3 are To/Cc/Bcc, other values have no invented meaning) and
  `PtypString` `PidTagDisplayName` `0x3001`, `PidTagAddressType` `0x3002`,
  `PidTagEmailAddress` `0x3003`, `PidTagSmtpAddress` `0x39FE`, each with
  its exact occurrence index. Missing fields are `None`; present but
  wrong-type/String8/malformed values are errors. The whole inventory
  is verified first, even with no recipients. A recipient storage
  missing its property stream, or with a malformed name, is an inventory
  error. Header counts are not verified; no address identity, SMTP
  equivalence, sender or completeness is inferred, and no graph/parity
  claim is made. Recipient extraction verifies the inventory once and
  reads each selected occurrence once from the same immutable input. The
  verified inventory's cumulative referenced-stream limit covers these
  selected streams; it does not qualify the compound-file engine itself.
- `sender_properties` returns the root sender and sent-representing name,
  address type, email address and SMTP address as separate source-bound
  properties. It does not equate these groups or decide which maps to an
  email header. Present unsupported or malformed text is an error; absent
  properties remain absent. It verifies the inventory before reading fields.
- `message_times` returns the raw FILETIME tick counts and source occurrence
  indices for root message submission and delivery separately, after inventory
  verification. Child properties are ignored; present fields with the wrong
  type return an error. It does not interpret property flags or sentinel values,
  convert to a calendar date, or choose a timeline event.
- `filetime_to_utc` converts caller-supplied raw FILETIME ticks to
  `chrono::DateTime<Utc>` without verifying their source. `message_times_utc`
  first verifies the inventory and converts the two source-bound properties
  independently. Both retain 100ns precision and the occurrence index,
  including on conversion errors. Absent properties stay absent; `0` and
  `u64::MAX` are conservatively unavailable. Raw extraction failures remain
  `EvidenceError`. A valid UTC conversion does not establish plausibility,
  authenticity, or suitability for a timeline.
- `message_text` is the root-owner text adapter:
  PidTagSubject `0x0037` and PidTagBody `0x1000` only, each strictly
  decoded via `decode_ptyp_string` and returned with its exact
  occurrence index. The entire inventory is verified first (including
  when neither field exists); absent => `None`, present-but-not-strictly-
  decodable (including String8 `0x001E`) => error. Recipient/attachment
  occurrences with the same IDs are ignored. No completeness or
  definitiveness is claimed for the plain-text body (HTML/other
  representations are not inspected), and no other email semantics are
  inferred. Inventory is regenerated once initially and again per decoded
  field; throughput on the qualification target has not been measured.
- `attachment_properties` returns raw, source-bound metadata per direct-root
  attachment storage (one entry per storage, including zero-occurrence):
  raw `PidTagAttachMethod` `0x3705` (`PtypInteger32`; unknown values retained,
  no interpretation), strict `PtypString` `PidTagAttachFilename` `0x3704`,
  `PidTagAttachLongFilename` `0x3707`, `PidTagAttachMimeTag` `0x370E`, and the
  `PidTagAttachDataBinary` `0x3701` occurrence index only after validating
  `PtypBinary` type, `declared_size == stream_len` (MS-OXMSG 2.4.2.2), and a
  full-stream locator. No filename precedence, path access, or conversion is
  applied. `resolve_by_value_attachment` revalidates the inventory and returns
  bytes only for method exactly 1 with validated data; all other methods,
  missing data/method, and forged/stale inventories are errors. Attachment
  storages with malformed names or missing property streams are inventory
  errors. `resolve_by_value_attachments` returns one ordered result per
  storage (duplicates preserved) carrying the same metadata plus an explicit
  status: by-value bytes only when method is exactly 1 and validated data
  exists, otherwise missing method, unsupported raw method, or missing data
  for method 1 — with no content returned for non-by-value statuses and no
  path/reference following. Inventory validation probes referenced streams.
  It reuses `attachment_properties` (whole-inventory
  verification, no partial success on any error), then reads each selected
  stream for output from a single `CompoundFile` on the same input, bounded per
  stream and cumulatively by existing limits. No conversion, completeness,
  firm-use or end-to-end timing claim is made. Each resolver call revalidates
  the file; multi-attachment throughput and header counts are unqualified.
  No MSG parity or conversion claim is made.
- No full `.msg` parity and no hostile-CFB qualification is claimed.

## Limitations (not established)

- Hostile-input resistance inside `cfb` (chain cycles, mini-stream
  bounds): not documented; only input/entry/stream/occurrence
  caps, `open_strict`, and per-stream read caps are enforced here.
- Property streams have per-stream and count limits, but no cumulative
  byte limit. Overlapping chains in malformed CFB inputs are unqualified.
- No original local timezone reconstruction from FILETIME.
- No named-property mapping, multi-valued splitting, non-by-value
  attachment-method semantics (methods other than 1
  are raw only and never resolved), verification of unreferenced
  streams, or `.eml` parity. Tests use synthetic fixtures
  only.

## Sources verified 2026-12-20 (public Microsoft specs)

- Attachment [data](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/813bca2d-5231-42a3-a2aa-45e2d041c9a5), [filename](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/d7f9161b-08ff-4844-9275-3b5be9c9bd0b), [long filename](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/676f8fb9-de2b-47ea-82cd-10d663e8ea3d), [MIME tag](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/510d52c8-35f9-4968-94ec-0b94b5ad4429), and [method](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxcmsg/252923d6-dd41-468b-9c57-d3f68051a516).
- [Client submission time](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/ca98145f-7f87-42b4-b0ef-124c6c6f8d83)
  `0x0039` and [message delivery time](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/76c027d8-c871-4e40-9a14-28f6596a7732)
  `0x0E06` are `PtypTime` (`0x0040`).
- Sender [name](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/a3fa83f4-4e38-4aa9-ab65-17fd14daae1a) `0x0C1A`, [address type](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/9d7e2170-a38a-41d7-8a61-cc9e1dfde98c) `0x0C1E`, [email address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/5d295c42-6a1d-4842-831e-08bd9e16613b) `0x0C1F`, and [SMTP address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/b970e688-7602-46ad-a7be-7df7bd09f7a6) `0x5D01`.
- Sent-representing [name](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/34c5170c-5c81-4a85-8cc8-31ae98d7f58c) `0x0042`, [address type](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/759bcd52-7ab4-4344-9c69-c84864d34d26) `0x0064`, [email address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/f3c1c713-509b-4c93-9531-346d8621b36e) `0x0065`, and [SMTP address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/03690c3c-cdf9-48b8-ad2e-f4b681bbeb1b) `0x5D02`.
- [Recipient type](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/b716fab4-1bb3-4a31-8e04-689f8239981e),
  [display name](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/38f57312-b4b1-4885-83e6-200fe0018154),
  [address type](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/13dc0b87-00df-44da-8e88-18fdb1ae2906),
  [email address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/7aaa3dcd-cba2-4d2c-a84c-9c9d4f309159),
  [SMTP address](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/f887c8e4-2081-4472-83a5-238b402ff046), and
  [recipient roles](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxcmail/5179c41a-75c9-46da-b7fa-b9da6783cc0a).
- MS-OXMSG 2.1.3 (variable-length/stream-backed list), 2.4.1
  (property-stream headers), 2.4.2.1 (flags) and 2.4.2.2 (Size semantics).
- MS-OXCDATA 2.11.1 (property-type widths/values).
- [PidTagSubject](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/f60d4b96-2afa-44be-9b05-77f1f06dab0b)
  `0x0037` and [PidTagBody](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/47171b46-6ec2-4b39-94dc-58098dc71374)
  `0x1000` are PtypString; PidTagBody is the unformatted body.
- [MS-OXCDATA 2.11.1](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxcdata/0c77892e-288e-435a-9c49-be1c20c7afdb)
  specifies UTF-16LE and a terminating NUL for `PtypString`;
  [MS-OXMSG 2.4.2.2](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxmsg/bac41dfb-c824-4e3c-9b5e-b61106f6739f)
  specifies its size field and nonempty-stream rule. The decoder's rejection
  of interior NULs and other unsupported variants is a conservative subset.

## Checks

Run and reported in the implementing change; see crate tests in
`crates/msg-evidence/tests/it/main.rs`.
