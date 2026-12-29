//! Offline conversion of one PDF or DOCX file to Markdown, plus a
//! structured layout view (pages and text regions with bounding boxes).
//!
//! The crate reports facts only: provenance, confidence and notes about
//! dropped content. It holds no app policy — wording such as
//! "unredacted" or "approximate" belongs to the consuming app.
//!
//! L1 scope: native text-layer PDF and DOCX conversion. The `ocr`
//! feature adds scanned-PDF and PNG/JPEG support with a caller-supplied
//! ONNX Runtime library and models; without it those inputs are reported as
//! [`ConvertError::Unsupported`]. No network access, no model downloads.

#![forbid(unsafe_code)]

mod docx;
#[cfg(feature = "ocr")]
mod indra;
#[cfg(feature = "ocr")]
mod ocr;
mod pdf;

pub use docx::docx_limits;
#[cfg(feature = "ocr")]
pub use ocr::{OcrConfig, convert_with_ocr};
pub use pdf::{MIN_OCR_PIXEL_AREA, pdf_options};

use std::fmt;

/// Input format, detected from magic bytes rather than file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Docx,
    Png,
    Jpeg,
}

/// Where a page's text came from. OCR variants arrive with L2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// Extracted from the document's native text layer.
    NativeText,
    /// Recognised by OCR (L2 only). A page with this value can also hold
    /// native text, such as a typed page with a picture of a receipt: its
    /// blocks and regions say which text is which.
    Ocr,
    /// The page needs OCR, but OCR produced nothing or could not run (L2
    /// only). `Conversion::dropped` holds the reason.
    Fallback,
}

/// A rectangular region of a page, in page points (PDF) or pixels (images).
///
/// PDF boxes use user space: origin bottom-left, `y` at the box's bottom
/// edge. Image (PNG/JPEG) boxes use pixels: origin top-left, `y` at the
/// top edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Bbox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One run of text on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub text: String,
    pub bbox: Option<Bbox>,
    pub provenance: Provenance,
    /// Mean recognition confidence; only set for OCR provenance.
    pub confidence: Option<f32>,
}

/// A part of a page's Markdown that comes from one kind of source. Text of
/// a picture has its own block, so that a caller can ask for a check of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub markdown: String,
    pub provenance: Provenance,
}

/// One page of the converted document. A DOCX is one page without regions.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub index: usize,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub regions: Vec<Region>,
    pub provenance: Provenance,
    pub confidence: Option<f32>,
    /// This page's part of [`Conversion::markdown`], in order; empty when
    /// no text was read. No block is blank.
    pub blocks: Vec<Block>,
}

impl Page {
    /// The Markdown of all blocks of this page.
    pub fn markdown(&self) -> String {
        self.blocks
            .iter()
            .map(|block| block.markdown.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// One block, or none if there is no text to put in it.
pub(crate) fn block(markdown: String, provenance: Provenance) -> Option<Block> {
    (!markdown.trim().is_empty()).then_some(Block {
        markdown,
        provenance,
    })
}

/// A fact about content that was not converted (empty page, unread image,
/// deleted text), or a reason to check OCR text (two pages in one image). Never hidden: callers surface these to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub page: Option<usize>,
    pub message: String,
}

/// Result of a successful conversion. An empty document is never a
/// success: conversion with no extractable text is an error instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub kind: Kind,
    /// The Markdown of every [`Page`] with text, in page order. A page
    /// without text leaves no trace here: read [`Conversion::dropped`].
    pub markdown: String,
    pub pages: Vec<Page>,
    pub dropped: Vec<Note>,
    /// The name and version of the engine that read the OCR text. `None` if no
    /// text comes from OCR.
    pub ocr_engine: Option<&'static str>,
}

/// Conversion bounds. Defaults are sized for a single firm document,
/// not for archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub max_input_bytes: usize,
    pub max_pages: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_input_bytes: 32 << 20,
            max_pages: 200,
        }
    }
}

#[derive(Debug)]
pub enum ConvertError {
    /// The input is a known kind we cannot convert yet, or has no
    /// extractable text. `reason` is plain-language and safe to show.
    Unsupported { reason: String },
    /// The document is encrypted and does not open without a password.
    PasswordRequired,
    /// An input, page or output bound was exceeded.
    LimitExceeded { what: String },
    /// The bytes are not a well-formed document of the detected kind.
    Malformed(String),
    /// The underlying parser failed.
    Engine(String),
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { reason } => write!(f, "unsupported: {reason}"),
            Self::PasswordRequired => write!(f, "the document needs a password"),
            Self::LimitExceeded { what } => write!(f, "limit exceeded: {what}"),
            Self::Malformed(msg) => write!(f, "malformed input: {msg}"),
            Self::Engine(msg) => write!(f, "conversion engine error: {msg}"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// Detect the format from magic bytes. A `kind_hint` that disagrees with
/// the magic bytes is an error, not silently overridden.
pub(crate) fn detect(input: &[u8], kind_hint: Option<Kind>) -> Result<Kind, ConvertError> {
    let detected = if input.starts_with(b"%PDF-") {
        Some(Kind::Pdf)
    } else if input.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(Kind::Png)
    } else if input.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Kind::Jpeg)
    } else if input.starts_with(b"PK\x03\x04") {
        Some(Kind::Docx)
    } else {
        None
    };
    match (detected, kind_hint) {
        (Some(kind), Some(hint)) if kind != hint => Err(ConvertError::Malformed(format!(
            "magic bytes indicate {kind:?} but hint said {hint:?}"
        ))),
        (Some(kind), _) => Ok(kind),
        (None, Some(hint)) => Err(ConvertError::Malformed(format!(
            "no recognised magic bytes for hinted {hint:?}"
        ))),
        (None, None) => Err(ConvertError::Unsupported {
            reason: "unrecognised file format".to_owned(),
        }),
    }
}

/// Bounds checks shared by every entry point, applied before parsing.
pub(crate) fn check_input(input: &[u8], opts: &Options) -> Result<(), ConvertError> {
    if input.is_empty() {
        return Err(ConvertError::Unsupported {
            reason: "empty input".to_owned(),
        });
    }
    if input.len() > opts.max_input_bytes {
        return Err(ConvertError::LimitExceeded {
            what: format!(
                "input of {} bytes exceeds max_input_bytes {}",
                input.len(),
                opts.max_input_bytes
            ),
        });
    }
    Ok(())
}

/// Convert one document. `input` is the whole file; `kind_hint` is
/// optional and must agree with the magic bytes when given.
pub fn convert(
    input: &[u8],
    kind_hint: Option<Kind>,
    opts: &Options,
) -> Result<Conversion, ConvertError> {
    check_input(input, opts)?;
    match detect(input, kind_hint)? {
        Kind::Pdf => pdf::convert_pdf(input, opts),
        Kind::Docx => docx::convert_docx(input, None),
        Kind::Png | Kind::Jpeg => Err(ConvertError::Unsupported {
            reason: "image input requires OCR, which is not available in this build".to_owned(),
        }),
    }
}
