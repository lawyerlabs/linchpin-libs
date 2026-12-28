//! Native text-layer PDF conversion via `pdf_oxide`.
//!
//! Scanned pages (no text layer) are not OCR'd in L1: they produce a
//! `dropped` note, and a document whose pages all come up empty is an
//! `Unsupported` error — never an empty success. A page whose text layer
//! does not cover a large image (a stamp typed on a scan) gets a note too.

use pdf_oxide::PdfDocument;
use pdf_oxide::converters::ConversionOptions;
use pdf_oxide::error::Error as PdfError;
use pdf_oxide::geometry::Rect;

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

/// Minimum embedded-image area, in pixels, before an image can be document
/// text. Smaller images are decorative (logos, rules, stamps) and only add
/// noise and cost. Named so the threshold is testable and auditable.
pub const MIN_OCR_PIXEL_AREA: u64 = 100_000;

/// Share of the page that images must cover before a page with a text layer
/// is checked for unread images.
const MIN_IMAGE_COVERAGE: f32 = 0.25;

/// Native characters over the images from which the text layer counts as the
/// text of those images, as in a searchable scan. A stamp or a page number
/// is far shorter; a line or two of a contract is about this long.
const MIN_COVERING_CHARS: usize = 200;

pub(crate) fn engine_err(e: PdfError) -> ConvertError {
    match e {
        PdfError::EncryptedPdf => ConvertError::PasswordRequired,
        e => ConvertError::Engine(e.to_string()),
    }
}

/// Open a PDF and check its page count against the bounds.
pub(crate) fn open(input: &[u8], opts: &Options) -> Result<(PdfDocument, usize), ConvertError> {
    let doc = PdfDocument::from_bytes(input.to_vec()).map_err(engine_err)?;
    // A locked file reads as empty pages, not as an error: ask first.
    if !doc.is_authenticated() {
        return Err(ConvertError::PasswordRequired);
    }
    let page_count = doc.page_count().map_err(engine_err)?;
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
    Ok((doc, page_count))
}

/// Extract one page from the native text layer: its Markdown and its
/// non-empty text regions. Shared by the L1 path and the OCR path.
pub(crate) fn native_page(doc: &PdfDocument, index: usize) -> Result<Page, ConvertError> {
    let markdown = doc.to_markdown(index, &pdf_options()).map_err(engine_err)?;
    let lines = doc.extract_text_lines(index).map_err(engine_err)?;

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

    Ok(Page {
        index,
        width: None,
        height: None,
        regions,
        provenance: Provenance::NativeText,
        confidence: None,
        markdown,
    })
}

pub(crate) fn has_text(page: &Page) -> bool {
    !page.markdown.trim().is_empty() || !page.regions.is_empty()
}

/// Does the page hold large images whose text the text layer does not carry?
///
/// A scan with a Bates number typed on it has a text layer, but that layer
/// is not the page. A searchable scan also has both, and there the text
/// layer lies over the image and is long.
pub(crate) fn has_unread_images(doc: &PdfDocument, page: &Page) -> Result<bool, ConvertError> {
    let (llx, lly, urx, ury) = doc.get_page_media_box(page.index).map_err(engine_err)?;
    let images: Vec<(Rect, u64)> = doc
        .page_image_handles(page.index)
        .map_err(engine_err)?
        .iter()
        .map(|image| (image.bbox, u64::from(image.width) * u64::from(image.height)))
        .collect();
    Ok(images_unread(
        &Rect::new(llx, lly, urx - llx, ury - lly),
        &images,
        &page.regions,
    ))
}

/// The rule behind [`has_unread_images`]: `images` are placements in page
/// space with their pixel areas. Areas are summed, because one scanned page
/// can arrive as many tiles.
fn images_unread(page: &Rect, images: &[(Rect, u64)], regions: &[Region]) -> bool {
    let overlap = |a: &Rect| {
        let w = (a.x + a.width).min(page.x + page.width) - a.x.max(page.x);
        let h = (a.y + a.height).min(page.y + page.height) - a.y.max(page.y);
        w.max(0.0) * h.max(0.0)
    };
    let covered: f32 = images.iter().map(|(bbox, _)| overlap(bbox)).sum();
    let pixels: u64 = images.iter().map(|(_, area)| area).sum();
    if pixels < MIN_OCR_PIXEL_AREA || covered < page.width * page.height * MIN_IMAGE_COVERAGE {
        return false;
    }
    let chars_over_images: usize = regions
        .iter()
        .filter(|region| {
            region.bbox.as_ref().is_some_and(|b| {
                let (x, y) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
                images
                    .iter()
                    .any(|(i, _)| x >= i.x && x <= i.x + i.width && y >= i.y && y <= i.y + i.height)
            })
        })
        .map(|region| region.text.chars().filter(|c| !c.is_whitespace()).count())
        .sum();
    chars_over_images < MIN_COVERING_CHARS
}

/// Join the pages into one result. `no_text` is the reason to report when no
/// page has text; the first dropped note is added, because it says why.
pub(crate) fn finish(
    pages: Vec<Page>,
    dropped: Vec<Note>,
    no_text: &str,
) -> Result<Conversion, ConvertError> {
    if !pages.iter().any(has_text) {
        return Err(ConvertError::Unsupported {
            reason: match dropped.first() {
                Some(note) => format!("{no_text}: {}", note.message),
                None => no_text.to_owned(),
            },
        });
    }
    let markdown = pages
        .iter()
        .map(|page| page.markdown.as_str())
        .filter(|markdown| !markdown.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    Ok(Conversion {
        kind: Kind::Pdf,
        markdown,
        pages,
        dropped,
    })
}

pub fn convert_pdf(input: &[u8], opts: &Options) -> Result<Conversion, ConvertError> {
    let (doc, page_count) = open(input, opts)?;
    let mut pages: Vec<Page> = Vec::with_capacity(page_count);
    let mut dropped: Vec<Note> = Vec::new();

    for index in 0..page_count {
        let page = native_page(&doc, index)?;
        let message = if !has_text(&page) {
            Some("page has no extractable text layer".to_owned())
        } else {
            match has_unread_images(&doc, &page) {
                Ok(true) => Some("page holds an image that was not read (needs OCR)".to_owned()),
                Ok(false) => None,
                Err(e) => Some(format!("images on the page could not be checked: {e}")),
            }
        };
        dropped.extend(message.map(|message| Note {
            page: Some(index),
            message,
        }));
        pages.push(page);
    }

    finish(
        pages,
        dropped,
        "PDF has no extractable text layer (scanned pages need OCR)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 612.0,
        height: 792.0,
    };

    fn line(text: &str, y: f32) -> Region {
        Region {
            text: text.to_owned(),
            bbox: Some(Bbox {
                x: 72.0,
                y,
                width: 400.0,
                height: 12.0,
            }),
            provenance: Provenance::NativeText,
            confidence: None,
        }
    }

    #[test]
    fn a_stamp_does_not_carry_the_text_of_a_scan() {
        let scan = [(PAGE, 2_000_000)];
        assert!(images_unread(&PAGE, &scan, &[line("ABC000123", 20.0)]));
    }

    #[test]
    fn a_searchable_scan_is_not_read_again() {
        let scan = [(PAGE, 2_000_000)];
        let long = "word ".repeat(MIN_COVERING_CHARS / 4 + 1);
        assert!(!images_unread(&PAGE, &scan, &[line(&long, 400.0)]));
    }

    #[test]
    fn text_beside_an_image_is_not_the_text_of_the_image() {
        let half = [(Rect::new(0.0, 0.0, 612.0, 396.0), 1_000_000)];
        let long = "word ".repeat(MIN_COVERING_CHARS);
        assert!(images_unread(&PAGE, &half, &[line(&long, 600.0)]));
        assert!(!images_unread(&PAGE, &half, &[line(&long, 200.0)]));
    }

    #[test]
    fn a_logo_is_ignored_and_tiles_count_together() {
        let logo = [(Rect::new(72.0, 700.0, 100.0, 40.0), 400_000)];
        assert!(!images_unread(&PAGE, &logo, &[line("Letterhead", 600.0)]));
        let tiles: Vec<(Rect, u64)> = (0..10)
            .map(|i| (Rect::new(0.0, 79.2 * i as f32, 612.0, 79.2), 50_000))
            .collect();
        assert!(images_unread(&PAGE, &tiles, &[line("ABC000123", 20.0)]));
    }
}
