//! Bounded raw inventory of a `.msg` file (a CFB compound file, MS-OXMSG).
//!
//! Evidence model: an occurrence is located by logical CFB storage/stream
//! path + byte offset/length *within that stream* + the SHA-256 of the
//! complete original bytes. Physical sector offsets are not used. `verify`
//! regenerates and compares the inventory, including its readability probes.
//! `checked_stream_slice` separately reads a hash-bound stream slice. The crate
//! reports raw facts only (paths, offsets, bytes, counts), except for the
//! single strict `decode_ptyp_string` subset below. The optional FILETIME
//! adapter converts raw ticks to UTC without choosing a timeline event.
//! It makes no `.eml` parity claim.
//!
//! `message_text`, `recipient_properties`, `sender_properties`,
//! `message_times`, `attachment_properties`,
//! `resolve_by_value_attachment` and `resolve_by_value_attachments` are the only field-semantic adapters: they map a fixed set
//! of MS-OXPROPS property IDs to strict values, retaining each occurrence
//! index for citation via the verified inventory. See their docs for scope
//! and strict limitations.
//!
//! Scope: property streams (`__properties_version1.0`) of the top-level
//! message, recipient and attachment storages, plus a raw entry inventory.
//! Embedded messages, multi-valued properties and unproven property types
//! are rejected, not inferred. Named-property mapping (`__nameid_version1.0`)
//! contents, multi-valued element splitting, attachment method semantics
//! and decoding other than strict PtypString are out of scope.
//!
//! Hostile input: input size, entry count, property-stream count and
//! per-stream read size are checked before / during parsing and returned
//! as errors. `cfb` exposes no documented chain-cycle or mini-stream
//! bounds, so those are *not* established here beyond the input-size cap
//! and `open_strict` rejection; see docs/msg-parity-evidence.md.

#![forbid(unsafe_code)]

use cfb::CompoundFile;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Seek, SeekFrom};

pub const PROP_STREAM: &str = "__properties_version1.0";

/// Bounds enforced before/during parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_entries: usize,
    pub max_property_streams: usize,
    /// Max bytes read from any single stream (property or value).
    pub max_stream_bytes: usize,
    pub max_occurrences: usize,
    /// Cumulative bytes of referenced value streams probed during `inventory`.
    pub max_referenced_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 32 << 20,
            max_entries: 10_000,
            max_property_streams: 1_000,
            max_stream_bytes: 16 << 20,
            max_occurrences: 100_000,
            max_referenced_bytes: 32 << 20,
        }
    }
}

/// Absolute caps: caller-supplied limits above these are rejected, so a
/// caller cannot widen bounds into unbounded allocation.
pub const MAX_LIMIT_INPUT_BYTES: usize = 256 << 20;
pub const MAX_LIMIT_ENTRIES: usize = 100_000;
pub const MAX_LIMIT_PROPERTY_STREAMS: usize = 10_000;
pub const MAX_LIMIT_STREAM_BYTES: usize = 64 << 20;
pub const MAX_LIMIT_OCCURRENCES: usize = 1_000_000;
pub const MAX_LIMIT_REFERENCED_BYTES: usize = 256 << 20;

fn validate_limits(limits: &Limits) -> Result<(), EvidenceError> {
    let bad = |what: &str, v: usize, cap: usize| -> Result<(), EvidenceError> {
        if v == 0 || v > cap {
            return Err(EvidenceError::LimitExceeded {
                what: format!("{what}={v} outside 1..={cap}"),
            });
        }
        Ok(())
    };
    bad(
        "max_input_bytes",
        limits.max_input_bytes,
        MAX_LIMIT_INPUT_BYTES,
    )?;
    bad("max_entries", limits.max_entries, MAX_LIMIT_ENTRIES)?;
    bad(
        "max_property_streams",
        limits.max_property_streams,
        MAX_LIMIT_PROPERTY_STREAMS,
    )?;
    bad(
        "max_stream_bytes",
        limits.max_stream_bytes,
        MAX_LIMIT_STREAM_BYTES,
    )?;
    bad(
        "max_occurrences",
        limits.max_occurrences,
        MAX_LIMIT_OCCURRENCES,
    )?;
    bad(
        "max_referenced_bytes",
        limits.max_referenced_bytes,
        MAX_LIMIT_REFERENCED_BYTES,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Storage,
    Stream,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    pub path: String,
    pub kind: EntryKind,
    /// Stream length in bytes; 0 for storages.
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locator {
    /// Logical CFB path, e.g. `/__recip_version1.0_#00000000/__substg1.0_3001001F`.
    pub stream_path: String,
    /// Byte offset within that stream.
    pub offset: u64,
    /// Byte length within that stream.
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    /// Owning storage path (`/` for the top-level message).
    pub owner: String,
    pub property_id: u16,
    pub property_type: u16,
    pub flags: u32,
    /// Offset of the 16-byte entry within the owning property stream.
    pub entry_offset: u64,
    pub locator: Locator,
    /// `Size` field from the entry, raw (stream-backed only).
    pub declared_size: Option<u32>,
    /// Raw 8-byte inline value (fixed-length only); never decoded.
    pub fixed_raw: Option<[u8; 8]>,
    /// Stream length from the CFB entry, raw (stream-backed only).
    /// The inventory does not compare this to `declared_size`; the strict
    /// PtypString decoder checks their relationship before decoding.
    pub stream_len: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub file_sha256: String,
    pub input_len: usize,
    pub entries: Vec<EntryInfo>,
    pub occurrences: Vec<Occurrence>,
}

#[derive(Debug)]
pub enum EvidenceError {
    LimitExceeded { what: String },
    Malformed(String),
    Engine(String),
}

impl std::fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LimitExceeded { what } => write!(f, "limit exceeded: {what}"),
            Self::Malformed(m) => write!(f, "malformed .msg input: {m}"),
            Self::Engine(m) => write!(f, "cfb engine error: {m}"),
        }
    }
}
impl std::error::Error for EvidenceError {}

fn io_err(e: std::io::Error) -> EvidenceError {
    EvidenceError::Engine(e.to_string())
}

pub fn file_sha256(input: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(input);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Stream-backed types handled here. PtypObject is rejected because its
/// storage semantics are not established by this inventory.
/// No bit masking: reserved/high bits make a type unproven, not
/// stream-backed. Multi-valued types are rejected before this check.
fn is_stream_backed(property_type: u16) -> bool {
    matches!(property_type, 0x001F | 0x001E | 0x0102 | 0x0048)
}

/// Header size by owner (MS-OXMSG 2.4.1): 32 top-level, 8 for a
/// recipient/attachment storage that is a direct child of the root with
/// the exact form `/__recip_version1.0_#<8 hex>` or
/// `/__attach_version1.0_#<8 hex>`. Anything else (nested, embedded
/// message, malformed suffix) is rejected, not guessed.
fn header_len(owner: &str) -> Result<usize, EvidenceError> {
    if owner == "/" {
        return Ok(32);
    }
    let is_root_child = |prefix: &str| -> bool {
        let Some(rest) = owner.strip_prefix(prefix) else {
            return false;
        };
        rest.len() == 9 && rest.starts_with('#') && rest[1..].bytes().all(|b| b.is_ascii_hexdigit())
    };
    if is_root_child("/__recip_version1.0_") || is_root_child("/__attach_version1.0_") {
        Ok(8)
    } else {
        Err(EvidenceError::Malformed(format!(
            "unsupported property-stream owner {owner:?}: only top-level and direct-root recipient/attachment storages are inventoried"
        )))
    }
}

fn read_stream<F: Read + Seek>(
    comp: &mut CompoundFile<F>,
    path: &str,
    limits: &Limits,
) -> Result<Vec<u8>, EvidenceError> {
    let entry = comp.entry(path).map_err(io_err)?;
    if entry.len() > limits.max_stream_bytes as u64 {
        return Err(EvidenceError::LimitExceeded {
            what: format!(
                "stream {path} length {} exceeds max_stream_bytes",
                entry.len()
            ),
        });
    }
    let stream = comp.open_stream(path).map_err(io_err)?;
    let mut buf = Vec::with_capacity(entry.len().min(limits.max_stream_bytes as u64) as usize);
    let cap =
        limits
            .max_stream_bytes
            .checked_add(1)
            .ok_or_else(|| EvidenceError::LimitExceeded {
                what: "max_stream_bytes overflow".to_owned(),
            })?;
    stream
        .take(cap as u64)
        .read_to_end(&mut buf)
        .map_err(io_err)?;
    if buf.len() as u64 != entry.len() {
        return Err(EvidenceError::Malformed(format!(
            "stream {path}: read {} bytes but entry length is {}",
            buf.len(),
            entry.len()
        )));
    }
    Ok(buf)
}

fn parse_property_stream(
    owner: &str,
    path: &str,
    bytes: &[u8],
    limits: &Limits,
    occurrences: &mut Vec<Occurrence>,
) -> Result<(), EvidenceError> {
    let header = header_len(owner)?;
    if bytes.len() < header || !(bytes.len() - header).is_multiple_of(16) {
        return Err(EvidenceError::Malformed(format!(
            "property stream {path}: length {} not header({header}) + 16*n",
            bytes.len()
        )));
    }
    let mut seen: HashSet<u16> = HashSet::new();
    for (i, chunk) in bytes[header..].as_chunks::<16>().0.iter().enumerate() {
        if occurrences.len() >= limits.max_occurrences {
            return Err(EvidenceError::LimitExceeded {
                what: "occurrence count".to_owned(),
            });
        }
        let property_type = u16::from_le_bytes([chunk[0], chunk[1]]);
        let property_id = u16::from_le_bytes([chunk[2], chunk[3]]);
        let flags = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let entry_offset = (header + i * 16) as u64;
        if !seen.insert(property_id) {
            return Err(EvidenceError::Malformed(format!(
                "duplicate property ID {property_id:04X} in {owner}: duplicate meaning not proven"
            )));
        }
        let tag = format!("{property_id:04X}{property_type:04X}");
        if property_type & 0x1000 != 0 {
            return Err(EvidenceError::Malformed(format!(
                "multi-valued property {:04X}/{:04X} in {owner}: N+1 stream structure not inventoried",
                property_id, property_type
            )));
        }
        if is_stream_backed(property_type) {
            let declared = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
            // Multi-valued variable-length: first stream is the length
            // stream. Record only that first stream; element splitting is
            // out of scope and must not be inferred.
            let value_path = format!("{}/__substg1.0_{tag}", owner.trim_end_matches('/'));
            occurrences.push(Occurrence {
                owner: owner.to_owned(),
                property_id,
                property_type,
                flags,
                entry_offset,
                locator: Locator {
                    stream_path: value_path,
                    offset: 0,
                    len: 0, // filled by caller after stream read
                },
                declared_size: Some(declared),
                fixed_raw: None,
                stream_len: None,
            });
        } else {
            // Fixed-length types with a value fitting the 8-byte field.
            // 0x0000/0x0001 and every unlisted type are rejected, not guessed.
            // Only MS-OXCDATA 2.11.1 types proven to fit the 8-byte
            // inline field: 0002,0003,0004,0005,0006,0007,000A,000B,
            // 0014,0040. 000D (PtypObject), 0009 and
            // 0010..=001D are not proven inline types and are rejected.
            if !matches!(
                property_type,
                0x0002
                    | 0x0003
                    | 0x0004
                    | 0x0005
                    | 0x0006
                    | 0x0007
                    | 0x000A
                    | 0x000B
                    | 0x0014
                    | 0x0040
            ) {
                return Err(EvidenceError::Malformed(format!(
                    "unsupported fixed-length property type {:04X} for {:04X} in {owner}",
                    property_type, property_id
                )));
            }
            let mut fixed_raw = [0u8; 8];
            fixed_raw.copy_from_slice(&chunk[8..16]);
            occurrences.push(Occurrence {
                owner: owner.to_owned(),
                property_id,
                property_type,
                flags,
                entry_offset,
                locator: Locator {
                    stream_path: path.to_owned(),
                    offset: entry_offset + 8,
                    len: 8,
                },
                declared_size: None,
                fixed_raw: Some(fixed_raw),
                stream_len: None,
            });
        }
    }
    Ok(())
}

/// Build a raw inventory. Preserves `walk` preorder and property-stream
/// order; duplicate property IDs within one owner are rejected.
pub fn inventory(input: &[u8], limits: &Limits) -> Result<Inventory, EvidenceError> {
    validate_limits(limits)?;
    if input.is_empty() {
        return Err(EvidenceError::Malformed("empty input".to_owned()));
    }
    if input.len() > limits.max_input_bytes {
        return Err(EvidenceError::LimitExceeded {
            what: format!("input of {} bytes exceeds max_input_bytes", input.len()),
        });
    }
    let mut comp = CompoundFile::open_strict(Cursor::new(input.to_vec())).map_err(io_err)?;
    let mut entries = Vec::new();
    let mut prop_streams = Vec::new();
    for entry in comp.walk() {
        if entries.len() >= limits.max_entries {
            return Err(EvidenceError::LimitExceeded {
                what: "entry count".to_owned(),
            });
        }
        let Some(path) = entry.path().to_str() else {
            return Err(EvidenceError::Malformed(
                "non-UTF-8 CFB entry path".to_owned(),
            ));
        };
        // `cfb` reports platform separators (backslash on Windows); all
        // inventory logic and output use canonical slash-separated paths.
        // Replacing only the platform separator leaves other characters,
        // including backslashes in names on Unix, untouched.
        let path = path.replace(std::path::MAIN_SEPARATOR, "/");
        if entry.is_stream() && entry.name() == PROP_STREAM {
            prop_streams.push(path.clone());
        }
        entries.push(EntryInfo {
            path,
            kind: if entry.is_stream() {
                EntryKind::Stream
            } else {
                EntryKind::Storage
            },
            len: if entry.is_stream() { entry.len() } else { 0 },
        });
    }
    if prop_streams.len() > limits.max_property_streams {
        return Err(EvidenceError::LimitExceeded {
            what: "property stream count".to_owned(),
        });
    }
    if !prop_streams
        .iter()
        .any(|path| path == "/__properties_version1.0")
    {
        return Err(EvidenceError::Malformed(
            "missing root property stream".to_owned(),
        ));
    }
    // Every direct-root recipient/attachment storage is a candidate even
    // when it has no occurrences: a malformed name or a missing property
    // stream is an error, never a silent omission.
    let stream_paths: HashSet<&str> = entries
        .iter()
        .filter(|e| e.kind == EntryKind::Stream)
        .map(|e| e.path.as_str())
        .collect();
    for entry in &entries {
        const RECIP_PREFIX: &str = "/__recip_version1.0_";
        const ATTACH_PREFIX: &str = "/__attach_version1.0_";
        let (prefix, kind) = if entry
            .path
            .get(..RECIP_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(RECIP_PREFIX))
        {
            (RECIP_PREFIX, "recipient")
        } else if entry
            .path
            .get(..ATTACH_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(ATTACH_PREFIX))
        {
            (ATTACH_PREFIX, "attachment")
        } else {
            continue;
        };
        if entry.kind != EntryKind::Storage {
            continue;
        }
        if entry.path.matches('/').count() != 1 {
            continue; // nested storages are not direct-root recipients/attachments
        }
        let Some(suffix) = entry.path.strip_prefix(prefix) else {
            return Err(EvidenceError::Malformed(format!(
                "unsupported {kind} storage name casing"
            )));
        };
        if !(suffix.len() == 9
            && suffix.starts_with('#')
            && suffix[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(EvidenceError::Malformed(format!(
                "malformed {kind} storage name {:?}: expected {prefix}#<8 hex>",
                entry.path
            )));
        }
        let prop_path = format!("{}/{}", entry.path, PROP_STREAM);
        if !stream_paths.contains(prop_path.as_str()) {
            return Err(EvidenceError::Malformed(format!(
                "{kind} storage {} missing {PROP_STREAM} stream",
                entry.path
            )));
        }
    }
    let mut occurrences = Vec::new();
    for path in &prop_streams {
        let owner = match path.rfind('/') {
            Some(0) => "/".to_owned(),
            Some(i) => path[..i].to_owned(),
            None => "/".to_owned(),
        };
        let bytes = read_stream(&mut comp, path, limits)?;
        parse_property_stream(&owner, path, &bytes, limits, &mut occurrences)?;
    }
    // Fill stream-backed locators via a path index (no occurrences*entries
    // scan). Probe each referenced stream for readability, discarding
    // contents, under per-stream and cumulative limits. declared_size and
    // stream_len are exposed as raw facts; no relation is asserted.
    let mut by_path = HashMap::new();
    for entry in &entries {
        if by_path.insert(entry.path.as_str(), entry).is_some() {
            return Err(EvidenceError::Malformed(format!(
                "duplicate CFB path {}",
                entry.path
            )));
        }
    }
    let mut referenced_total: u64 = 0;
    for occ in &mut occurrences {
        if occ.declared_size.is_some() {
            let Some(info) = by_path.get(occ.locator.stream_path.as_str()) else {
                return Err(EvidenceError::Malformed(format!(
                    "property {:04X}/{:04X} in {}: value stream {} not present",
                    occ.property_id, occ.property_type, occ.owner, occ.locator.stream_path
                )));
            };
            if info.kind != EntryKind::Stream {
                return Err(EvidenceError::Malformed(format!(
                    "value path {} is not a stream",
                    occ.locator.stream_path
                )));
            }
            if info.len > limits.max_stream_bytes as u64 {
                return Err(EvidenceError::LimitExceeded {
                    what: format!(
                        "referenced stream {} length {} exceeds max_stream_bytes",
                        occ.locator.stream_path, info.len
                    ),
                });
            }
            referenced_total = referenced_total.checked_add(info.len).ok_or_else(|| {
                EvidenceError::LimitExceeded {
                    what: "referenced bytes overflow".to_owned(),
                }
            })?;
            if referenced_total > limits.max_referenced_bytes as u64 {
                return Err(EvidenceError::LimitExceeded {
                    what: "cumulative referenced value-stream bytes exceed max_referenced_bytes"
                        .to_owned(),
                });
            }
            // Readability probe: consume and discard; retain nothing.
            let stream = comp
                .open_stream(occ.locator.stream_path.as_str())
                .map_err(io_err)?;
            let mut stream = stream.take(info.len + 1);
            let mut seen_bytes: u64 = 0;
            let mut discard = [0u8; 8192];
            loop {
                let n = stream.read(&mut discard).map_err(io_err)?;
                if n == 0 {
                    break;
                }
                seen_bytes = seen_bytes.checked_add(n as u64).ok_or_else(|| {
                    EvidenceError::Malformed("referenced stream read overflow".to_owned())
                })?;
            }
            if seen_bytes != info.len {
                return Err(EvidenceError::Malformed(format!(
                    "referenced stream {} readable length {seen_bytes} != entry length {}",
                    occ.locator.stream_path, info.len
                )));
            }
            occ.locator.len = info.len;
            occ.stream_len = Some(info.len);
        }
    }
    Ok(Inventory {
        file_sha256: file_sha256(input),
        input_len: input.len(),
        entries,
        occurrences,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub hash_matches: bool,
    pub occurrences_checked: usize,
    pub failures: Vec<String>,
}

/// Checked stream-slice resolver. Binds the read to the caller-supplied
/// SHA-256 of the complete original bytes, uses checked offset arithmetic,
/// and caps the slice by `limits`. Returns only bytes inside one stream.
pub fn checked_stream_slice(
    input: &[u8],
    expected_sha256: &str,
    limits: &Limits,
    stream_path: &str,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, EvidenceError> {
    validate_limits(limits)?;
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return Err(EvidenceError::LimitExceeded {
            what: "input size".to_owned(),
        });
    }
    if file_sha256(input) != expected_sha256 {
        return Err(EvidenceError::Malformed(
            "input SHA-256 does not match expected".to_owned(),
        ));
    }
    if len > limits.max_stream_bytes as u64 {
        return Err(EvidenceError::LimitExceeded {
            what: format!("slice len {len} exceeds max_stream_bytes"),
        });
    }
    let end = offset
        .checked_add(len)
        .ok_or_else(|| EvidenceError::Malformed("offset + len overflow".to_owned()))?;
    let mut comp = CompoundFile::open_strict(Cursor::new(input.to_vec())).map_err(io_err)?;
    let entry = comp.entry(stream_path).map_err(io_err)?;
    if !entry.is_stream() || end > entry.len() {
        return Err(EvidenceError::Malformed(format!(
            "slice offset {offset} len {len} outside stream {stream_path}"
        )));
    }
    let mut stream = comp.open_stream(stream_path).map_err(io_err)?;
    stream.seek(SeekFrom::Start(offset)).map_err(io_err)?;
    let mut buf = vec![0u8; len as usize];
    stream.read_exact(&mut buf).map_err(io_err)?;
    Ok(buf)
}

/// Decode one verified `PtypString` (`0x001F`) occurrence to a `String`.
///
/// Strict subset only (MS-OXCDATA 2.11.1: UTF-16LE with terminating null;
/// MS-OXMSG 2.4.2.2: `Size` is stream bytes + 2 and at least one character):
/// resolves via [`resolve_occurrence`] first, so forged/stale inventories
/// are refused before any bytes are decoded. Rejects wrong types, missing
/// or mismatched `declared_size`/`stream_len`, empty or odd-length streams,
/// invalid UTF-16LE (no lossy replacement), a missing final NUL, interior
/// NULs, and NUL-only text. Returns the text without the final NUL. No
/// message field semantics are inferred and no `.eml` parity is claimed.
pub fn decode_ptyp_string(
    input: &[u8],
    inv: &Inventory,
    occurrence_index: usize,
    limits: &Limits,
) -> Result<String, EvidenceError> {
    let bytes = resolve_occurrence(input, inv, occurrence_index, limits)?;
    // `resolve_occurrence` regenerated and compared the inventory, so this
    // occurrence is exactly the verified one.
    let occ = inv.occurrences.get(occurrence_index).ok_or_else(|| {
        EvidenceError::Malformed(format!("occurrence index {occurrence_index} out of range"))
    })?;
    decode_ptyp_string_bytes(occ, &bytes)
}

fn decode_ptyp_string_bytes(occ: &Occurrence, bytes: &[u8]) -> Result<String, EvidenceError> {
    let bad = |m: &str| EvidenceError::Malformed(format!("PtypString occurrence: {m}"));
    if occ.property_type != 0x001F {
        return Err(bad(&format!(
            "property type {:04X} is not PtypString (001F)",
            occ.property_type
        )));
    }
    let (Some(declared_size), Some(stream_len)) = (occ.declared_size, occ.stream_len) else {
        return Err(bad("missing declared_size or stream_len"));
    };
    if bytes.len() as u64 != stream_len {
        return Err(bad(
            "resolved stream length differs from inventory stream_len",
        ));
    }
    if declared_size as u64 != bytes.len() as u64 + 2 {
        return Err(bad("declared_size is not stream length + 2"));
    }
    if bytes.is_empty() {
        return Err(bad("empty stream"));
    }
    if !bytes.len().is_multiple_of(2) {
        return Err(bad("odd-length stream: not UTF-16LE units"));
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    if units.last() != Some(&0) {
        return Err(bad("missing final UTF-16 NUL terminator"));
    }
    let text_units = &units[..units.len() - 1];
    if text_units.is_empty() {
        return Err(bad("NUL-only text: at least one character required"));
    }
    if text_units.contains(&0) {
        return Err(bad("interior NUL in text"));
    }
    // Strict decode: unpaired surrogates are errors, never lossy-replaced.
    char::decode_utf16(text_units.iter().copied())
        .collect::<Result<String, _>>()
        .map_err(|_| bad("invalid UTF-16LE (unpaired surrogate)"))
}

/// Regeneration check (not independent source-span verification): regenerate
/// under `limits` and compare field-for-field with `inv` (hash, entries and
/// every occurrence, including metadata, offsets and stream lengths).
/// Caller-forged metadata cannot pass: only a regeneration-equal
/// inventory verifies.
pub fn verify(input: &[u8], inv: &Inventory, limits: &Limits) -> VerifyReport {
    let mut failures = Vec::new();
    if validate_limits(limits).is_err() {
        failures.push("caller limits outside absolute caps".to_owned());
        return VerifyReport {
            hash_matches: false,
            occurrences_checked: 0,
            failures,
        };
    }
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return VerifyReport {
            hash_matches: false,
            occurrences_checked: 0,
            failures: vec!["input size outside limits (checked before hashing)".to_owned()],
        };
    }
    let hash_matches = file_sha256(input) == inv.file_sha256 && input.len() == inv.input_len;
    if !hash_matches {
        failures.push("file SHA-256 or length does not match inventory".to_owned());
    }
    match inventory(input, limits) {
        Ok(fresh) => {
            if fresh != *inv {
                failures.push("regenerated inventory differs from supplied inventory".to_owned());
            }
            VerifyReport {
                hash_matches,
                occurrences_checked: fresh.occurrences.len(),
                failures,
            }
        }
        Err(e) => {
            failures.push(format!("regeneration failed: {e}"));
            VerifyReport {
                hash_matches,
                occurrences_checked: 0,
                failures,
            }
        }
    }
}

/// PidTagSubject (MS-OXPROPS): subject, type PtypString.
pub const PID_TAG_SUBJECT: u16 = 0x0037;
/// PidTagBody (MS-OXPROPS): unformatted/plain-text body, type PtypString.
pub const PID_TAG_BODY: u16 = 0x1000;

/// A decoded root-owner property value plus its exact index in
/// `Inventory::occurrences`, so a consumer can retain the inventory's
/// source hash, owner, property id/type and locator for citation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextField {
    pub value: String,
    pub occurrence_index: usize,
}

/// Root-owner subject and plain-text body property values only. Each is
/// `None` iff no root-owner occurrence with that property ID exists in the
/// verified inventory. This does not assert the body is complete or
/// definitive: other body representations (e.g. HTML) are not inspected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageText {
    pub subject: Option<TextField>,
    pub body: Option<TextField>,
}

/// Extract root-owner PidTagSubject (`0x0037`) and PidTagBody (`0x1000`)
/// values, each strictly decoded as PtypString via [`decode_ptyp_string`].
///
/// Sources (Microsoft Open Specifications, MS-OXPROPS):
/// - [PidTagSubject](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/f60d4b96-2afa-44be-9b05-77f1f06dab0b)
/// - [PidTagBody](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxprops/47171b46-6ec2-4b39-94dc-58098dc71374)
///
/// Strict limitations: the entire inventory is verified against `input`
/// under `limits` before anything is returned, including when neither
/// field exists. Only occurrences with owner `"/"` count; recipient and
/// attachment occurrences with the same property IDs are ignored. A
/// present root occurrence that is not strictly decodable PtypString
/// (including PtypString8 `0x001E` or malformed UTF-16LE) is an error,
/// never `None`. No other email semantics are inferred.
pub fn message_text(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<MessageText, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let mut out = MessageText::default();
    for (idx, occ) in inv.occurrences.iter().enumerate() {
        if occ.owner != "/" {
            continue;
        }
        let slot = match occ.property_id {
            PID_TAG_SUBJECT => Some(&mut out.subject),
            PID_TAG_BODY => Some(&mut out.body),
            _ => None,
        };
        if let Some(slot) = slot {
            // Verified above; decode_ptyp_string re-verifies and errors
            // on any non-PtypString / malformed present value.
            let value = decode_ptyp_string(input, inv, idx, limits)?;
            *slot = Some(TextField {
                value,
                occurrence_index: idx,
            });
        }
    }
    Ok(out)
}

/// PidTagRecipientType (MS-OXPROPS): recipient role, type PtypInteger32.
pub const PID_TAG_RECIPIENT_TYPE: u16 = 0x0C15;
/// PidTagDisplayName (MS-OXPROPS): type PtypString.
pub const PID_TAG_DISPLAY_NAME: u16 = 0x3001;
/// PidTagAddressType (MS-OXPROPS): type PtypString.
pub const PID_TAG_ADDRESS_TYPE: u16 = 0x3002;
/// PidTagEmailAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_EMAIL_ADDRESS: u16 = 0x3003;
/// PidTagSmtpAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_SMTP_ADDRESS: u16 = 0x39FE;

/// Raw `PidTagRecipientType` value plus its exact `Inventory::occurrences`
/// index. Values 1, 2 and 3 are the spec's To/Cc/Bcc codes; any other raw
/// value is retained as-is with no invented meaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientType {
    pub value: u32,
    pub occurrence_index: usize,
}

/// One direct-root recipient storage's extracted properties. Every such
/// storage yields one entry, including storages with zero occurrences.
/// Missing properties are `None`; present-but-wrong-type or malformed
/// properties are errors (see [`recipient_properties`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecipientProperties {
    pub storage_path: String,
    pub recipient_type: Option<RecipientType>,
    pub display_name: Option<TextField>,
    pub address_type: Option<TextField>,
    pub email_address: Option<TextField>,
    pub smtp_address: Option<TextField>,
}

/// Extract the five verified recipient properties for every direct-root
/// recipient storage (`/__recip_version1.0_#<8 hex>`), in inventory entry
/// order, one entry per distinct storage path.
///
/// Strict limitations: the entire inventory is verified against `input`
/// under `limits` before anything is returned, including when there are
/// no recipients. `PidTagRecipientType` must be `PtypInteger32`
/// (`0x0003`); the other four must be strictly decodable `PtypString`
/// (including rejecting `PtypString8` `0x001E`). Header counts are not
/// verified, and no address identity, SMTP equivalence, sender or
/// completeness is inferred. No `.eml` parity is claimed.
pub fn recipient_properties(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<Vec<RecipientProperties>, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let mut comp = CompoundFile::open_strict(Cursor::new(input)).map_err(io_err)?;
    let mut by_owner: HashMap<&str, Vec<(usize, &Occurrence)>> = HashMap::new();
    for (idx, occ) in inv.occurrences.iter().enumerate() {
        by_owner
            .entry(occ.owner.as_str())
            .or_default()
            .push((idx, occ));
    }
    let mut out = Vec::new();
    for entry in &inv.entries {
        if entry.kind != EntryKind::Storage
            || !entry.path.starts_with("/__recip_version1.0_")
            || entry.path.matches('/').count() != 1
        {
            continue;
        }
        let mut rec = RecipientProperties {
            storage_path: entry.path.clone(),
            ..Default::default()
        };
        for &(idx, occ) in by_owner.get(entry.path.as_str()).into_iter().flatten() {
            match occ.property_id {
                PID_TAG_RECIPIENT_TYPE => {
                    if occ.property_type != 0x0003 {
                        return Err(EvidenceError::Malformed(format!(
                            "PidTagRecipientType in {}: type {:04X} is not PtypInteger32 (0003)",
                            entry.path, occ.property_type
                        )));
                    }
                    let raw = occ.fixed_raw.ok_or_else(|| {
                        EvidenceError::Malformed(format!(
                            "PidTagRecipientType in {}: missing inline value",
                            entry.path
                        ))
                    })?;
                    rec.recipient_type = Some(RecipientType {
                        value: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
                        occurrence_index: idx,
                    });
                }
                PID_TAG_DISPLAY_NAME
                | PID_TAG_ADDRESS_TYPE
                | PID_TAG_EMAIL_ADDRESS
                | PID_TAG_SMTP_ADDRESS => {
                    let value = read_ptyp_string_stream(&mut comp, occ, limits)?;
                    let field = TextField {
                        value,
                        occurrence_index: idx,
                    };
                    match occ.property_id {
                        PID_TAG_DISPLAY_NAME => rec.display_name = Some(field),
                        PID_TAG_ADDRESS_TYPE => rec.address_type = Some(field),
                        PID_TAG_EMAIL_ADDRESS => rec.email_address = Some(field),
                        _ => rec.smtp_address = Some(field),
                    }
                }
                _ => {}
            }
        }
        out.push(rec);
    }
    Ok(out)
}

/// Read and strictly decode one verified occurrence's complete PtypString
/// stream, bounded by `limits`. Caller must have verified `inv` first.
fn read_ptyp_string_stream<F: Read + Seek>(
    comp: &mut CompoundFile<F>,
    occ: &Occurrence,
    limits: &Limits,
) -> Result<String, EvidenceError> {
    if occ.property_type != 0x001F
        || occ.locator.offset != 0
        || Some(occ.locator.len) != occ.stream_len
    {
        return Err(EvidenceError::Malformed(
            "text occurrence is not a complete PtypString stream".to_owned(),
        ));
    }
    let bytes = read_stream(comp, &occ.locator.stream_path, limits)?;
    decode_ptyp_string_bytes(occ, &bytes)
}

/// PidTagSenderName (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENDER_NAME: u16 = 0x0C1A;
/// PidTagSenderAddressType (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENDER_ADDRESS_TYPE: u16 = 0x0C1E;
/// PidTagSenderEmailAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENDER_EMAIL_ADDRESS: u16 = 0x0C1F;
/// PidTagSenderSmtpAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENDER_SMTP_ADDRESS: u16 = 0x5D01;
/// PidTagSentRepresentingName (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENT_REPRESENTING_NAME: u16 = 0x0042;
/// PidTagSentRepresentingAddressType (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENT_REPRESENTING_ADDRESS_TYPE: u16 = 0x0064;
/// PidTagSentRepresentingEmailAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENT_REPRESENTING_EMAIL_ADDRESS: u16 = 0x0065;
/// PidTagSentRepresentingSmtpAddress (MS-OXPROPS): type PtypString.
pub const PID_TAG_SENT_REPRESENTING_SMTP_ADDRESS: u16 = 0x5D02;

/// One sender identity group: optional PtypString fields, each retaining
/// its exact `Inventory::occurrences` index. Absence is `None`; a present
/// non-Unicode or malformed value is an error, never `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SenderIdentityGroup {
    pub name: Option<TextField>,
    pub address_type: Option<TextField>,
    pub email_address: Option<TextField>,
    pub smtp_address: Option<TextField>,
}

/// Root-owner sender and sent-representing property groups, kept distinct.
/// They are not asserted to be the same identity, are not assigned to any
/// `From` or `Sender` header, and a non-SMTP address is not equated with
/// the SMTP address.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SenderProperties {
    pub sender: SenderIdentityGroup,
    pub sent_representing: SenderIdentityGroup,
}

/// Extract root-owner sender (`0x0C1A`, `0x0C1E`, `0x0C1F`, `0x5D01`) and
/// sent-representing (`0x0042`, `0x0064`, `0x0065`, `0x5D02`) properties,
/// each strictly decoded as PtypString after one inventory verification,
/// using the stream reader shared with [`recipient_properties`].
///
/// Strict limitations: the entire inventory is verified against `input`
/// under `limits` before anything is returned, including when no fields
/// exist. Only occurrences with owner `"/"` count; identical IDs in child
/// storages are ignored. A present root occurrence that is not strictly
/// decodable PtypString (including PtypString8 `0x001E` or malformed
/// UTF-16LE) is an error, never `None`. No dates are decoded and no
/// `.eml` parity or graph claim is made.
pub fn sender_properties(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<SenderProperties, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let mut comp = CompoundFile::open_strict(Cursor::new(input)).map_err(io_err)?;
    let mut out = SenderProperties::default();
    for (idx, occ) in inv.occurrences.iter().enumerate() {
        if occ.owner != "/" {
            continue;
        }
        let slot = match occ.property_id {
            PID_TAG_SENDER_NAME => &mut out.sender.name,
            PID_TAG_SENDER_ADDRESS_TYPE => &mut out.sender.address_type,
            PID_TAG_SENDER_EMAIL_ADDRESS => &mut out.sender.email_address,
            PID_TAG_SENDER_SMTP_ADDRESS => &mut out.sender.smtp_address,
            PID_TAG_SENT_REPRESENTING_NAME => &mut out.sent_representing.name,
            PID_TAG_SENT_REPRESENTING_ADDRESS_TYPE => &mut out.sent_representing.address_type,
            PID_TAG_SENT_REPRESENTING_EMAIL_ADDRESS => &mut out.sent_representing.email_address,
            PID_TAG_SENT_REPRESENTING_SMTP_ADDRESS => &mut out.sent_representing.smtp_address,
            _ => continue,
        };
        *slot = Some(TextField {
            value: read_ptyp_string_stream(&mut comp, occ, limits)?,
            occurrence_index: idx,
        });
    }
    Ok(out)
}

/// PidTagClientSubmitTime (MS-OXPROPS): client submission time, type PtypTime.
pub const PID_TAG_CLIENT_SUBMIT_TIME: u16 = 0x0039;
/// PidTagMessageDeliveryTime (MS-OXPROPS): message delivery time, type PtypTime.
pub const PID_TAG_MESSAGE_DELIVERY_TIME: u16 = 0x0E06;

/// Raw PtypTime FILETIME count of 100-nanosecond intervals since 1601-01-01,
/// plus its exact `Inventory::occurrences` index. No calendar conversion, sentinel
/// interpretation or authenticity claim is made; `0` and `u64::MAX` are
/// preserved as raw counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFileTime {
    pub ticks: u64,
    pub occurrence_index: usize,
}

/// Root-owner submission and delivery raw FILETIME tick counts, kept
/// distinct. Each is `None` iff no root-owner occurrence with that ID exists
/// in the verified inventory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageTimes {
    pub submission: Option<RawFileTime>,
    pub delivery: Option<RawFileTime>,
}

/// Extract root-owner PidTagClientSubmitTime (`0x0039`) and
/// PidTagMessageDeliveryTime (`0x0E06`) as raw little-endian `u64` FILETIME
/// tick counts from their 8-byte `fixed_raw` values.
///
/// Strict scope: the entire inventory is verified against `input` under
/// `limits` before anything is returned, including when neither field
/// exists. Only occurrences with owner `"/"` count; child occurrences with
/// the same IDs are ignored. A present root occurrence must be `PtypTime`
/// (`0x0040`) with a `fixed_raw` value, otherwise it is an error, never
/// `None`. No calendar conversion, timezone assumption, sentinel
/// interpretation, timeline-date selection or authenticity assertion is
/// made, and no `.eml` parity or qualification claim is made.
pub fn message_times(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<MessageTimes, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let mut out = MessageTimes::default();
    for (idx, occ) in inv.occurrences.iter().enumerate() {
        if occ.owner != "/" {
            continue;
        }
        let slot = match occ.property_id {
            PID_TAG_CLIENT_SUBMIT_TIME => &mut out.submission,
            PID_TAG_MESSAGE_DELIVERY_TIME => &mut out.delivery,
            _ => continue,
        };
        if occ.property_type != 0x0040 {
            return Err(EvidenceError::Malformed(format!(
                "time property {:04X}: type {:04X} is not PtypTime (0040)",
                occ.property_id, occ.property_type
            )));
        }
        let raw = occ.fixed_raw.ok_or_else(|| {
            EvidenceError::Malformed(format!(
                "time property {:04X}: missing fixed_raw value",
                occ.property_id
            ))
        })?;
        *slot = Some(RawFileTime {
            ticks: u64::from_le_bytes(raw),
            occurrence_index: idx,
        });
    }
    Ok(out)
}

/// Why a raw FILETIME tick count has no UTC date/time here. Boundary values
/// are conservatively unavailable; no authenticity is implied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTimeError {
    /// `0`: the FILETIME epoch itself; treated as unavailable, not a date.
    Zero { occurrence_index: usize },
    /// `u64::MAX`: treated as unavailable, not a date.
    Max { occurrence_index: usize },
    /// Tick count outside chrono's representable `DateTime<Utc>` range.
    OutOfRange { occurrence_index: usize },
}

impl std::fmt::Display for FileTimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Zero { .. } => write!(f, "FILETIME tick count 0 is unavailable"),
            Self::Max { .. } => write!(f, "FILETIME tick count u64::MAX is unavailable"),
            Self::OutOfRange { .. } => write!(f, "FILETIME tick count outside chrono range"),
        }
    }
}
impl std::error::Error for FileTimeError {}

/// A converted FILETIME, retaining the exact source occurrence index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtcFileTime {
    pub utc: DateTime<Utc>,
    pub occurrence_index: usize,
}

/// Submission and delivery UTC times, kept distinct. `None` iff the raw
/// source occurrence was absent; a present occurrence carries its own
/// conversion result, so one unavailable value does not hide the other.
/// No timeline event is selected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageTimesUtc {
    pub submission: Option<Result<UtcFileTime, FileTimeError>>,
    pub delivery: Option<Result<UtcFileTime, FileTimeError>>,
}

/// Convert raw FILETIME ticks to UTC. An occurrence index is evidence only
/// when the input was obtained from a verified inventory. FILETIME counts 100ns
/// intervals since 1601-01-01T00:00:00Z; the Unix epoch is 11,644,473,600s
/// later. All arithmetic is checked; calendar conversion is delegated to
/// chrono (`from_timestamp`), preserving exact 100ns precision as
/// nanoseconds. No timezone guessing: the result is always `Utc`.
pub fn filetime_to_utc(raw: &RawFileTime) -> Result<UtcFileTime, FileTimeError> {
    if raw.ticks == 0 {
        return Err(FileTimeError::Zero {
            occurrence_index: raw.occurrence_index,
        });
    }
    if raw.ticks == u64::MAX {
        return Err(FileTimeError::Max {
            occurrence_index: raw.occurrence_index,
        });
    }
    let secs_since_1601 = raw.ticks / 10_000_000;
    let nanos = (raw.ticks % 10_000_000 * 100) as u32;
    let secs = i64::try_from(secs_since_1601)
        .map_err(|_| FileTimeError::OutOfRange {
            occurrence_index: raw.occurrence_index,
        })?
        .checked_sub(11_644_473_600)
        .ok_or(FileTimeError::OutOfRange {
            occurrence_index: raw.occurrence_index,
        })?;
    let utc = DateTime::from_timestamp(secs, nanos).ok_or(FileTimeError::OutOfRange {
        occurrence_index: raw.occurrence_index,
    })?;
    Ok(UtcFileTime {
        utc,
        occurrence_index: raw.occurrence_index,
    })
}

/// Convert [`message_times`] output to UTC, preserving distinct sources,
/// occurrence indices and absence. Only raw extraction/verification
/// failures are [`EvidenceError`]; each present field independently
/// carries `Ok`/`Err(FileTimeError)`, never a guessed date.
pub fn message_times_utc(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<MessageTimesUtc, EvidenceError> {
    let raw = message_times(input, inv, limits)?;
    Ok(MessageTimesUtc {
        submission: raw.submission.as_ref().map(filetime_to_utc),
        delivery: raw.delivery.as_ref().map(filetime_to_utc),
    })
}

/// PidTagAttachDataBinary (MS-OXPROPS): attachment data, type PtypBinary.
pub const PID_TAG_ATTACH_DATA_BINARY: u16 = 0x3701;
/// PidTagAttachFilename: type PtypString.
pub const PID_TAG_ATTACH_FILENAME: u16 = 0x3704;
/// PidTagAttachMethod: type PtypInteger32. 1 = by value; other values are raw only.
pub const PID_TAG_ATTACH_METHOD: u16 = 0x3705;
/// PidTagAttachLongFilename: type PtypString.
pub const PID_TAG_ATTACH_LONG_FILENAME: u16 = 0x3707;
/// PidTagAttachMimeTag: type PtypString.
pub const PID_TAG_ATTACH_MIME_TAG: u16 = 0x370E;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentMethod {
    pub value: u32,
    pub occurrence_index: usize,
}

/// One direct-root attachment storage's raw occurrence metadata. Every such
/// storage yields one entry, including zero-occurrence storages. No filename
/// precedence, path access, conversion, or method interpretation is applied;
/// unknown method values are retained raw.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AttachmentProperties {
    pub storage_path: String,
    pub method: Option<AttachmentMethod>,
    pub filename: Option<TextField>,
    pub long_filename: Option<TextField>,
    pub mime_tag: Option<TextField>,
    pub data_occurrence_index: Option<usize>,
}

fn validate_binary_data_occ(occ: &Occurrence) -> Result<(), EvidenceError> {
    if occ.property_type != 0x0102 {
        return Err(EvidenceError::Malformed(format!(
            "PidTagAttachDataBinary in {}: type {:04X} is not PtypBinary (0102)",
            occ.owner, occ.property_type
        )));
    }
    let (Some(declared), Some(stream_len)) = (occ.declared_size, occ.stream_len) else {
        return Err(EvidenceError::Malformed(format!(
            "PidTagAttachDataBinary in {}: missing declared_size or stream_len",
            occ.owner
        )));
    };
    // MS-OXMSG 2.4.2.2: Size equals the stream length for PtypBinary.
    if declared as u64 != stream_len {
        return Err(EvidenceError::Malformed(format!(
            "PidTagAttachDataBinary in {}: declared_size {declared} != stream_len {stream_len}",
            occ.owner
        )));
    }
    if occ.locator.offset != 0 || occ.locator.len != stream_len {
        return Err(EvidenceError::Malformed(format!(
            "PidTagAttachDataBinary in {}: locator does not represent the full stream",
            occ.owner
        )));
    }
    Ok(())
}

/// Extract raw metadata for every direct-root attachment storage
/// (`/__attach_version1.0_#<8 hex>`), in inventory entry order. Verifies the
/// entire inventory first, even with no attachments. Absent fields are `None`;
/// present wrong-type or malformed values are errors. Root/recipient fields
/// are ignored. `data_occurrence_index` is exposed only after validating the
/// binary size/locator above.
pub fn attachment_properties(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<Vec<AttachmentProperties>, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let mut comp = CompoundFile::open_strict(Cursor::new(input)).map_err(io_err)?;
    let mut by_owner: HashMap<&str, Vec<(usize, &Occurrence)>> = HashMap::new();
    for (idx, occ) in inv.occurrences.iter().enumerate() {
        by_owner
            .entry(occ.owner.as_str())
            .or_default()
            .push((idx, occ));
    }
    let mut out = Vec::new();
    for entry in &inv.entries {
        if entry.kind != EntryKind::Storage
            || !entry.path.starts_with("/__attach_version1.0_")
            || entry.path.matches('/').count() != 1
        {
            continue;
        }
        let mut att = AttachmentProperties {
            storage_path: entry.path.clone(),
            ..Default::default()
        };
        for &(idx, occ) in by_owner.get(entry.path.as_str()).into_iter().flatten() {
            match occ.property_id {
                PID_TAG_ATTACH_METHOD => {
                    if occ.property_type != 0x0003 {
                        return Err(EvidenceError::Malformed(format!(
                            "PidTagAttachMethod in {}: type {:04X} is not PtypInteger32 (0003)",
                            entry.path, occ.property_type
                        )));
                    }
                    let raw = occ.fixed_raw.ok_or_else(|| {
                        EvidenceError::Malformed(format!(
                            "PidTagAttachMethod in {}: missing inline value",
                            entry.path
                        ))
                    })?;
                    att.method = Some(AttachmentMethod {
                        value: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
                        occurrence_index: idx,
                    });
                }
                PID_TAG_ATTACH_DATA_BINARY => {
                    validate_binary_data_occ(occ)?;
                    att.data_occurrence_index = Some(idx);
                }
                PID_TAG_ATTACH_FILENAME
                | PID_TAG_ATTACH_LONG_FILENAME
                | PID_TAG_ATTACH_MIME_TAG => {
                    let field = TextField {
                        value: read_ptyp_string_stream(&mut comp, occ, limits)?,
                        occurrence_index: idx,
                    };
                    match occ.property_id {
                        PID_TAG_ATTACH_FILENAME => att.filename = Some(field),
                        PID_TAG_ATTACH_LONG_FILENAME => att.long_filename = Some(field),
                        _ => att.mime_tag = Some(field),
                    }
                }
                _ => {}
            }
        }
        out.push(att);
    }
    Ok(out)
}

/// Resolve by-value attachment bytes for one direct-root attachment storage.
/// Revalidates the inventory against `input`; returns bytes only when the
/// method is exactly 1 and a validated data occurrence is present. Other
/// methods (references, embedded, storage, unknown) and missing data are
/// errors. Paths/references are never followed.
pub fn resolve_by_value_attachment(
    input: &[u8],
    inv: &Inventory,
    storage_path: &str,
    limits: &Limits,
) -> Result<Vec<u8>, EvidenceError> {
    if inventory(input, limits)? != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    if !inv
        .entries
        .iter()
        .any(|e| e.kind == EntryKind::Storage && e.path == storage_path)
        || !storage_path.starts_with("/__attach_version1.0_")
        || storage_path.matches('/').count() != 1
    {
        return Err(EvidenceError::Malformed(format!(
            "not a direct-root attachment storage: {storage_path}"
        )));
    }
    let mut method: Option<u32> = None;
    let mut data: Option<&Occurrence> = None;
    for occ in &inv.occurrences {
        if occ.owner != storage_path {
            continue;
        }
        match occ.property_id {
            PID_TAG_ATTACH_METHOD => {
                if occ.property_type != 0x0003 {
                    return Err(EvidenceError::Malformed(
                        "PidTagAttachMethod is not PtypInteger32 (0003)".to_owned(),
                    ));
                }
                let raw = occ.fixed_raw.ok_or_else(|| {
                    EvidenceError::Malformed("PidTagAttachMethod: missing inline value".to_owned())
                })?;
                method = Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]));
            }
            PID_TAG_ATTACH_DATA_BINARY => {
                validate_binary_data_occ(occ)?;
                data = Some(occ);
            }
            _ => {}
        }
    }
    if method != Some(1) {
        return Err(EvidenceError::Malformed(format!(
            "attachment {storage_path}: method is not by-value (1): {method:?}"
        )));
    }
    let occ = data.ok_or_else(|| {
        EvidenceError::Malformed(format!("attachment {storage_path}: no data property"))
    })?;
    checked_stream_slice(
        input,
        &inv.file_sha256,
        limits,
        &occ.locator.stream_path,
        occ.locator.offset,
        occ.locator.len,
    )
}

/// Outcome for one attachment storage in `resolve_by_value_attachments`.
/// Content is returned only for `ByValue`. Inventory validation probes
/// referenced streams; paths and references are never followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentBatchStatus {
    /// Method is exactly 1 and validated data was present; bytes are the
    /// complete verified data stream (possibly empty).
    ByValue { data: Vec<u8> },
    /// No `PidTagAttachMethod` occurrence for this storage.
    MissingMethod,
    /// Method present but not exactly 1; raw value retained.
    UnsupportedMethod { method: u32 },
    /// Method is exactly 1 but no `PidTagAttachDataBinary` occurrence.
    MissingData,
}

/// One ordered batch result: the `attachment_properties` metadata for a
/// storage plus its resolution status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentResolution {
    pub properties: AttachmentProperties,
    pub status: AttachmentBatchStatus,
}

/// Resolve every direct-root attachment storage in one pass, in
/// `attachment_properties` order, one result per storage (duplicates kept
/// as separate occurrences). Reuses `attachment_properties(input, inv,
/// limits)`, which verifies the entire inventory and validates metadata;
/// any invalid property type/size, invalid inventory, tampering, invalid
/// input/limits or stream failure is an error with no partial success.
/// Then opens a single `CompoundFile` on the same immutable `input` and
/// reads each selected verified full data stream once via `read_stream`.
/// Each data occurrence's index, owner, type, size and locator are checked
/// against the verified inventory before reading. After verification,
/// content is read for output only when method is 1 and data exists; missing/unsupported methods
/// and missing data are statuses with no returned data, and missing data is
/// never conflated with empty bytes. Validation can still reject malformed
/// properties or streams belonging to an unsupported method. Each stream is bounded by
/// `max_stream_bytes`; cumulative selected bytes by `max_referenced_bytes`.
pub fn resolve_by_value_attachments(
    input: &[u8],
    inv: &Inventory,
    limits: &Limits,
) -> Result<Vec<AttachmentResolution>, EvidenceError> {
    let props = attachment_properties(input, inv, limits)?;
    let mut comp = CompoundFile::open_strict(Cursor::new(input)).map_err(io_err)?;
    let mut cumulative: u64 = 0;
    let mut out = Vec::with_capacity(props.len());
    for att in props {
        let status = match att.method.as_ref() {
            None => AttachmentBatchStatus::MissingMethod,
            Some(m) if m.value != 1 => AttachmentBatchStatus::UnsupportedMethod { method: m.value },
            Some(_) => {
                let Some(idx) = att.data_occurrence_index else {
                    out.push(AttachmentResolution {
                        properties: att,
                        status: AttachmentBatchStatus::MissingData,
                    });
                    continue;
                };
                let occ = inv.occurrences.get(idx).ok_or_else(|| {
                    EvidenceError::Malformed(format!(
                        "attachment {}: data occurrence index {idx} out of range",
                        att.storage_path
                    ))
                })?;
                if occ.owner != att.storage_path || occ.property_id != PID_TAG_ATTACH_DATA_BINARY {
                    return Err(EvidenceError::Malformed(format!(
                        "attachment {}: data occurrence {idx} owner/id mismatch",
                        att.storage_path
                    )));
                }
                validate_binary_data_occ(occ)?;
                cumulative = cumulative.checked_add(occ.locator.len).ok_or_else(|| {
                    EvidenceError::LimitExceeded {
                        what: "cumulative selected attachment bytes overflow".to_owned(),
                    }
                })?;
                if cumulative > limits.max_referenced_bytes as u64 {
                    return Err(EvidenceError::LimitExceeded {
                        what: format!(
                            "cumulative selected attachment bytes {cumulative} exceed max_referenced_bytes {}",
                            limits.max_referenced_bytes
                        ),
                    });
                }
                let data = read_stream(&mut comp, &occ.locator.stream_path, limits)?;
                if data.len() as u64 != occ.locator.len {
                    return Err(EvidenceError::Malformed(format!(
                        "attachment {}: read {} bytes but locator len is {}",
                        att.storage_path,
                        data.len(),
                        occ.locator.len
                    )));
                }
                AttachmentBatchStatus::ByValue { data }
            }
        };
        out.push(AttachmentResolution {
            properties: att,
            status,
        });
    }
    Ok(out)
}

/// Resolve one occurrence only if `inv` regenerates exactly from `input`.
/// Forged or stale inventories are refused before any stream is read.
/// Fixed occurrences return their raw inline bytes; stream-backed
/// occurrences return the full stream via the hash-bound slice resolver.
pub fn resolve_occurrence(
    input: &[u8],
    inv: &Inventory,
    occurrence_index: usize,
    limits: &Limits,
) -> Result<Vec<u8>, EvidenceError> {
    validate_limits(limits)?;
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return Err(EvidenceError::LimitExceeded {
            what: "input size".to_owned(),
        });
    }
    let fresh = inventory(input, limits)?;
    if fresh != *inv {
        return Err(EvidenceError::Malformed(
            "supplied inventory does not regenerate from input".to_owned(),
        ));
    }
    let occ = fresh.occurrences.get(occurrence_index).ok_or_else(|| {
        EvidenceError::Malformed(format!("occurrence index {occurrence_index} out of range"))
    })?;
    if let Some(raw) = occ.fixed_raw {
        return Ok(raw.to_vec());
    }
    checked_stream_slice(
        input,
        &fresh.file_sha256,
        limits,
        &occ.locator.stream_path,
        occ.locator.offset,
        occ.locator.len,
    )
}
