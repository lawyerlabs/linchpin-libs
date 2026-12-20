# Attribution

- `cfb 0.17.0` (MIT), https://github.com/mdsteele/rust-cfb — Compound File Binary reader/writer; public API
  only (`CompoundFile::open_strict`, `walk`, `entry`, `open_stream`).
  No source copied.
- `sha2 0.11.3` (MIT OR Apache-2.0), https://github.com/RustCrypto/hashes — SHA-256 of complete original bytes.
- `chrono 0.4.46` (MIT OR Apache-2.0), https://github.com/chronotope/chrono — UTC calendar conversion of FILETIME ticks (`DateTime::from_timestamp`, `std` feature only).
- `fnv 1.0.7` (Apache-2.0 OR MIT), https://github.com/servo/rust-fnv,
  and `web-time 1.1.0` (MIT OR Apache-2.0),
  https://github.com/daxpedda/web-time — transitive dependencies of `cfb`.
- Other transitive dependency licences and sources are recorded in
  `crates/doc-convert/ATTRIBUTION.md`.
- Format: public MS-OXMSG / MS-OXPROPS specifications
  (learn.microsoft.com/en-us/openspecs). No GPL/LGPL/AGPL or proprietary
  source used; all fixtures are self-generated in tests.
