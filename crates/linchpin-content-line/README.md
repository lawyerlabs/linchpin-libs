# linchpin-content-line

Syntax-level parser for iCalendar (RFC 5545 §3.1–3.2) and vCard
(RFC 6350 §3.2) content lines. Handles CRLF physical lines, folding,
`group.name` prefixes, parameters (including quoted values), and raw
values, reporting 1-based physical line ranges. Parameter values stay
raw because iCalendar and vCard do not give commas identical meanings.
No decoding, no
component/property semantics, no I/O, no dependencies. Malformed
syntax is rejected with a typed error; hostile input is bounded by
`Limits`. Licensed MIT OR Apache-2.0.

Specifications: [RFC 5545](https://www.rfc-editor.org/rfc/rfc5545#section-3.1)
and [RFC 6350](https://www.rfc-editor.org/rfc/rfc6350#section-3.2).

Input must already be valid UTF-8 with CRLF endings. In particular, this
interface cannot recover a UTF-8 character split across a fold; callers
must report that input as unsupported rather than silently normalizing it.
Property-specific validation, escaped-value decoding, components and time
zones are the caller's responsibility. This syntax parser alone does not
provide calendar or contact ingestion.
