//! Native text-layer PDF conversion via `pdf_oxide`.
//!
//! Scanned pages (no text layer) are not OCR'd in L1: they produce a
//! `dropped` note, and a document whose pages all come up empty is an
//! `Unsupported` error — never an empty success.

use pdf_oxide::PdfDocument;
use pdf_oxide::converters::ConversionOptions;

use crate::{Bbox, Conversion, ConvertError, Kind, Note, Options, Page, Provenance, Region};

/// Markdown conversion options for `pdf_oxide`: heading detection on
/// (font-size clustering), no tables (the spike showed `extract_tables`
/// dropping columns), no embedded images.
pub fn pdf_options() -> ConversionOptions {
    ConversionOptions {
        preserve_layout: false,
        detect_headings: true,
        extract_tables: false,
        include_images: false,
        image_output_dir: None,
        embed_images: false,
        strip_running_headers_footers: false,
        ..ConversionOptions::default()
    }
}

/// Extract one page from the native text layer: its rendered Markdown and
/// its non-empty text regions. Shared by the L1 path and the OCR path (a
/// page with a text layer is never OCR'd).
pub(crate) fn native_page(doc: &PdfDocument, index: usize) -> Result<(Page, String), ConvertError> {
    let markdown = doc
        .to_markdown(index, &pdf_options())
        .map_err(|e| ConvertError::Engine(e.to_string()))?;
    let lines = doc
        .extract_text_lines(index)
        .map_err(|e| ConvertError::Engine(e.to_string()))?;

    let regions: Vec<Region> = lines
        .into_iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| Region {
            text: line.text,
            bbox: Some(Bbox {
                x: line.bbox.x,
                y: line.bbox.y,
                width: line.bbox.width,
                height: line.bbox.height,
            }),
            provenance: Provenance::NativeText,
            confidence: None,
        })
        .collect();

    let page = Page {
        index,
        width: None,
        height: None,
        regions,
        provenance: Provenance::NativeText,
        confidence: None,
    };
    Ok((page, markdown))
}

pub fn convert_pdf(input: &[u8], opts: &Options) -> Result<Conversion, ConvertError> {
    let doc =
        PdfDocument::from_bytes(input.to_vec()).map_err(|e| ConvertError::Engine(e.to_string()))?;
    let page_count = doc
        .page_count()
        .map_err(|e| ConvertError::Engine(e.to_string()))?;
    if page_count > opts.max_pages {
        return Err(ConvertError::LimitExceeded {
            what: format!("{page_count} pages exceeds max_pages {}", opts.max_pages),
        });
    }
    if page_count == 0 {
        return Err(ConvertError::Unsupported {
            reason: "PDF has no pages".to_owned(),
        });
    }

    let mut markdown_pages: Vec<String> = Vec::with_capacity(page_count);
    let mut pages: Vec<Page> = Vec::with_capacity(page_count);
    let mut dropped: Vec<Note> = Vec::new();
    let mut any_text = false;

    for index in 0..page_count {
        let (page, markdown) = native_page(&doc, index)?;

        if markdown.trim().is_empty() && page.regions.is_empty() {
            dropped.push(Note {
                page: Some(index),
                message: "page has no extractable text layer".to_owned(),
            });
        } else {
            any_text = true;
        }

        if !markdown.trim().is_empty() {
            markdown_pages.push(markdown);
        }
        pages.push(page);
    }

    if !any_text {
        return Err(ConvertError::Unsupported {
            reason: "PDF has no extractable text layer (scanned pages need OCR)".to_owned(),
        });
    }

    Ok(Conversion {
        kind: Kind::Pdf,
        markdown: markdown_pages.join("\n\n---\n\n"),
        pages,
        dropped,
    })
}
