# Sealed store primitives

`Cipher` reads and writes the version 1 AES-256-GCM format used by the public
Linchpin Client sealed store: one version byte, a 12-byte random nonce, and
ciphertext followed by the authentication tag. Callers must bind each record
and its context with associated data, and hold and manage keys securely.

The optional `unix-filesystem` feature exposes the client-compatible key-file,
private-directory, lock, atomic-write, bounded-read and identifier helpers.
The feature is Unix-only pending Windows validation; it must be explicitly
enabled by a Unix consumer. The caller owns access control, record boundaries,
retention, backup, lock ordering, and key lifecycle. In particular,
`load_or_create_key` requires exclusive ownership of the supplied state
directory lock. These primitives do not protect against an attacker who can
alter the process or its trusted directories.
