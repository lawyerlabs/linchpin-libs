//! DOCX conversion via `office_oxide`.
//!
//! Limits are carried per document through `ParseOptions` (a
//! thread-local scope inside `office_oxide`), so no process-wide
//! `set_max_*` call is made: concurrent conversions cannot change each
//! other's bounds. `OnIncomplete::Error` turns a limit-truncated read
//! into an error instead of truncated Markdown presented as success.

use std::io::Cursor;
use std::sync::Arc;

use office_oxide::limits::Limits;
use office_oxide::options::{OnIncomplete, ParseOptions};
use office_oxide::{Document, DocumentFormat};

use crate::{Block, Conversion, ConvertError, Kind, Note, Page, Provenance, block};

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

fn open(input: &[u8], options: &ParseOptions) -> Result<Document, ConvertError> {
    Document::from_reader_with(Cursor::new(input.to_vec()), DocumentFormat::Docx, options)
        .map_err(|e| ConvertError::Engine(e.to_string()))
}

/// The text of one picture, and the reasons to check it.
pub(crate) struct PictureText {
    pub markdown: String,
    pub notes: Vec<String>,
}

/// Reads the text of one picture. `None` means that it is too small to hold
/// document text.
pub(crate) type ReadPicture<'a> = &'a mut dyn FnMut(&[u8]) -> Result<Option<PictureText>, String>;

/// Convert a DOCX. DOCX bounds come from [`docx_limits`]; the caller checks
/// the input size. Without `read_picture`, pictures get a dropped note.
pub(crate) fn convert_docx(
    input: &[u8],
    read_picture: Option<ReadPicture<'_>>,
) -> Result<Conversion, ConvertError> {
    let doc = open(input, &parse_options())?;
    let text = doc.to_markdown();

    // Tracked deletions are not in the text. Read the file again with them
    // to find out if there are any: a caller must not lose them silently.
    let mut with_deleted = parse_options();
    with_deleted.include_deleted_text = true;
    let mut messages: Vec<String> = Vec::new();
    if open(input, &with_deleted)?.to_markdown() != text {
        messages.push("text marked as deleted by tracked changes was left out".to_owned());
    }

    let mut blocks: Vec<Block> = block(text, Provenance::NativeText).into_iter().collect();
    let pictures = pictures(&doc);
    match read_picture {
        // The parser does not tie a picture to its place in the Markdown, so
        // the text of the pictures follows the text of the document.
        Some(read) => {
            for picture in &pictures {
                match picture
                    .as_deref()
                    .ok_or_else(|| "its data is damaged".to_owned())
                    .and_then(&mut *read)
                {
                    Ok(Some(text)) => {
                        messages.extend(text.notes);
                        match block(text.markdown, Provenance::Ocr) {
                            Some(block) => blocks.push(block),
                            None => messages.push("a picture produced no OCR text".to_owned()),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => messages.push(format!("a picture could not be read: {e}")),
                }
            }
        }
        None if !pictures.is_empty() => messages.push(format!(
            "{} picture(s) were not read (needs OCR)",
            pictures.len()
        )),
        None => {}
    }

    if blocks.is_empty() {
        return Err(ConvertError::Unsupported {
            reason: match messages.first() {
                Some(message) => format!("DOCX has no extractable text: {message}"),
                None => "DOCX has no extractable text".to_owned(),
            },
        });
    }
    let provenance = if blocks.iter().any(|b| b.provenance == Provenance::Ocr) {
        Provenance::Ocr
    } else {
        Provenance::NativeText
    };
    let page = Page {
        index: 0,
        width: None,
        height: None,
        regions: Vec::new(),
        provenance,
        confidence: None,
        blocks,
    };
    Ok(Conversion {
        kind: Kind::Docx,
        markdown: page.markdown(),
        pages: vec![page],
        dropped: messages
            .into_iter()
            .map(|message| Note {
                page: None,
                message,
            })
            .collect(),
        ocr_engine: None,
    })
}

/// The bytes of each picture, once, in the order of the relationship IDs
/// (`rId2` before `rId10`). `None` is a picture that does not unpack.
fn pictures(doc: &Document) -> Vec<Option<Arc<[u8]>>> {
    let Some(docx) = doc.as_docx() else {
        return Vec::new();
    };
    let mut found: Vec<_> = docx.pictures().collect();
    found.sort_by_key(|(id, _, _)| (id.len(), *id));
    let mut pictures: Vec<Option<Arc<[u8]>>> = Vec::new();
    for (_, picture, _) in found {
        let bytes = picture.bytes();
        if bytes.is_none() || !pictures.contains(&bytes) {
            pictures.push(bytes);
        }
    }
    pictures
}
