//! Native text-layer PDF conversion via `pdf_oxide`.
//!
//! Scanned pages (no text layer) are not OCR'd in L1: they produce a
//! `dropped` note, and a document whose pages all come up empty is an
//! `Unsupported` error — never an empty success. A page with an image
//! that its text layer does not cover gets a note too.

use pdf_oxide::converters::ConversionOptions;
use pdf_oxide::error::Error as PdfError;
use pdf_oxide::geometry::Rect;
use pdf_oxide::{PdfDocument, PdfImageHandle};

use crate::{Bbox, Conversion, ConvertError, Kind, Note, Options, Page, Provenance, Region, block};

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

/// Native characters over an image from which the text layer counts as the
/// text of that image, as in a searchable scan. A stamp or a page number
/// is far shorter; a line or two of a contract is about this long.
pub(crate) const MIN_COVERING_CHARS: usize = 200;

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
        blocks: block(markdown, Provenance::NativeText)
            .into_iter()
            .collect(),
    })
}

pub(crate) fn has_text(page: &Page) -> bool {
    !page.blocks.is_empty() || !page.regions.is_empty()
}

/// The images on a page whose text the text layer does not carry.
///
/// On a page without a text layer these are all images. On a typed page they
/// are the pictures: a scan under a typed Bates number, a photo of a receipt.
/// A searchable scan has both, and there the text layer lies over the image.
pub(crate) fn unread_images<'a>(
    doc: &'a PdfDocument,
    page: &Page,
) -> Result<Vec<PdfImageHandle<'a>>, ConvertError> {
    let images = doc.page_image_handles(page.index).map_err(engine_err)?;
    if !has_text(page) {
        return Ok(images);
    }
    let placed: Vec<(Rect, u64)> = images
        .iter()
        .map(|image| (image.bbox, u64::from(image.width) * u64::from(image.height)))
        .collect();
    let unread = unread(&placed, &page.regions);
    Ok(images
        .into_iter()
        .enumerate()
        .filter(|(i, _)| unread.contains(i))
        .map(|(_, image)| image)
        .collect())
}

/// The rule behind [`unread_images`]: `images` are placements in page space
/// with their pixel areas. Images that touch count as one, because one
/// scanned page can arrive as many tiles.
fn unread(images: &[(Rect, u64)], regions: &[Region]) -> Vec<usize> {
    let touch = |a: &Rect, b: &Rect| {
        a.x <= b.x + b.width + 1.0
            && b.x <= a.x + a.width + 1.0
            && a.y <= b.y + b.height + 1.0
            && b.y <= a.y + a.height + 1.0
    };
    let mut groups: Vec<(Rect, Vec<usize>)> = Vec::new();
    for (i, (bbox, _)) in images.iter().enumerate() {
        let (mut hull, mut members) = (*bbox, vec![i]);
        while let Some(at) = groups.iter().position(|(other, _)| touch(&hull, other)) {
            let (other, others) = groups.swap_remove(at);
            let (x, y) = (hull.x.min(other.x), hull.y.min(other.y));
            hull = Rect::new(
                x,
                y,
                (hull.x + hull.width).max(other.x + other.width) - x,
                (hull.y + hull.height).max(other.y + other.height) - y,
            );
            members.extend(others);
        }
        groups.push((hull, members));
    }

    groups
        .into_iter()
        .filter(|(hull, members)| {
            let pixels: u64 = members.iter().map(|&i| images[i].1).sum();
            let chars: usize = regions
                .iter()
                .filter(|region| {
                    region.bbox.as_ref().is_some_and(|b| {
                        let (x, y) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
                        x >= hull.x
                            && x <= hull.x + hull.width
                            && y >= hull.y
                            && y <= hull.y + hull.height
                    })
                })
                .map(|region| char_count(&region.text))
                .sum();
            pixels >= MIN_OCR_PIXEL_AREA && chars < MIN_COVERING_CHARS
        })
        .flat_map(|(_, members)| members)
        .collect()
}

pub(crate) fn char_count(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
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
        .map(Page::markdown)
        .filter(|markdown| !markdown.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    Ok(Conversion {
        kind: Kind::Pdf,
        markdown,
        pages,
        dropped,
        ocr_engine: None,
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
            match unread_images(&doc, &page) {
                Ok(images) if images.is_empty() => None,
                Ok(images) => Some(format!(
                    "{} image(s) on the page were not read (needs OCR)",
                    images.len()
                )),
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
        assert_eq!(unread(&scan, &[line("ABC000123", 20.0)]), [0]);
    }

    #[test]
    fn a_searchable_scan_is_not_read_again() {
        let long = "word ".repeat(MIN_COVERING_CHARS / 4 + 1);
        let strips: Vec<(Rect, u64)> = (0..10)
            .map(|i| (Rect::new(0.0, 79.2 * i as f32, 612.0, 79.2), 200_000))
            .collect();
        for images in [vec![(PAGE, 2_000_000)], strips] {
            assert!(unread(&images, &[line(&long, 400.0)]).is_empty());
        }
    }

    #[test]
    fn a_picture_on_a_typed_page_is_unread() {
        let long = "word ".repeat(MIN_COVERING_CHARS);
        // The second picture is far from the first. Text lies over it.
        let pictures = [
            (Rect::new(72.0, 500.0, 200.0, 100.0), 400_000),
            (Rect::new(72.0, 100.0, 400.0, 100.0), 400_000),
        ];
        let text = [line(&long, 700.0), line(&long, 150.0)];
        assert_eq!(unread(&pictures, &text), [0]);
    }

    #[test]
    fn a_small_logo_is_ignored_but_small_tiles_count_together() {
        let logo = [(Rect::new(72.0, 700.0, 100.0, 40.0), 9_000)];
        assert!(unread(&logo, &[line("Letterhead", 600.0)]).is_empty());
        let tiles: Vec<(Rect, u64)> = (0..10)
            .map(|i| (Rect::new(0.0, 79.2 * i as f32, 612.0, 79.2), 50_000))
            .collect();
        assert_eq!(unread(&tiles, &[line("ABC000123", 20.0)]).len(), 10);
    }
}
