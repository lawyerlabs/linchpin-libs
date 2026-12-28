//! DOCX conversion via `office_oxide`.
//!
//! Limits are carried per document through `ParseOptions` (a
//! thread-local scope inside `office_oxide`), so no process-wide
//! `set_max_*` call is made: concurrent conversions cannot change each
//! other's bounds. `OnIncomplete::Error` turns a limit-truncated read
//! into an error instead of truncated Markdown presented as success.

use std::io::Cursor;

use office_oxide::limits::Limits;
use office_oxide::options::{OnIncomplete, ParseOptions};
use office_oxide::{Document, DocumentFormat};

use crate::{Conversion, ConvertError, Kind, Note, Options, Page, Provenance};

/// Fixed DOCX policy for untrusted input, tightened from
/// `Limits::strict()` (an eighth of `office_oxide`'s defaults). A
/// single firm document fits easily; anything larger is rejected
/// before full expansion. `Limits` is non-exhaustive, so build it
/// from `strict()` and tighten the fields that matter most.
pub fn docx_limits() -> Limits {
    let mut limits = Limits::strict();
    limits.package_entries = 10_000;
    limits.package_bytes = 64 << 20;
    limits.part_bytes = 16 << 20;
    limits.inflate_ratio = 100;
    limits.embedded_depth = 1;
    limits.embedded_packages = 4;
    limits.text_chars = 4_194_304;
    limits.memory_bytes = 128 << 20;
    limits
}

fn parse_options() -> ParseOptions {
    let mut options = ParseOptions::strict();
    options.limits = docx_limits();
    options.on_incomplete = OnIncomplete::Error;
    options
}

fn markdown(input: &[u8], options: &ParseOptions) -> Result<String, ConvertError> {
    Document::from_reader_with(Cursor::new(input.to_vec()), DocumentFormat::Docx, options)
        .map(|doc| doc.to_markdown())
        .map_err(|e| ConvertError::Engine(e.to_string()))
}

pub fn convert_docx(input: &[u8], opts: &Options) -> Result<Conversion, ConvertError> {
    let _ = opts; // DOCX bounds come from DOCX_LIMITS; input size checked by caller.
    let markdown = markdown(input, &parse_options())?;
    if markdown.trim().is_empty() {
        return Err(ConvertError::Unsupported {
            reason: "DOCX has no extractable text".to_owned(),
        });
    }

    // Tracked deletions are not in the text. Read the file again with them
    // to find out if there are any: a caller must not lose them silently.
    let mut with_deleted = parse_options();
    with_deleted.include_deleted_text = true;
    let mut dropped = Vec::new();
    if self::markdown(input, &with_deleted)? != markdown {
        dropped.push(Note {
            page: None,
            message: "text marked as deleted by tracked changes was left out".to_owned(),
        });
    }

    Ok(Conversion {
        kind: Kind::Docx,
        markdown: markdown.clone(),
        pages: vec![Page {
            index: 0,
            width: None,
            height: None,
            regions: Vec::new(),
            provenance: Provenance::NativeText,
            confidence: None,
            markdown,
        }],
        dropped,
    })
}
