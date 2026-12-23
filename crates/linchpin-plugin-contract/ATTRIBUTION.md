# Linchpin plugin contract attribution

The manifest and approval matching derive from LawyerLabs' firm-app validator
and approval checker at `f01177f` and `1fc88d62a`. The source and this port use
MIT OR Apache-2.0.

| Dependency | License | Use |
|---|---|---|
| [chrono](https://crates.io/crates/chrono) | MIT OR Apache-2.0 | Parse source timestamps |
| [ring](https://crates.io/crates/ring) | Apache-2.0 AND ISC | Verify catalogue and app plugin signatures |
| [serde](https://crates.io/crates/serde) and [serde_json](https://crates.io/crates/serde_json) | MIT OR Apache-2.0 | Decode bounded JSON |
| [sha2](https://crates.io/crates/sha2) | MIT OR Apache-2.0 | Digest exact manifest bytes |
| [url](https://crates.io/crates/url) | MIT OR Apache-2.0 | Check HTTPS destinations and links |
