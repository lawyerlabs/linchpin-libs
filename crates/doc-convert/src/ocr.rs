//! OCR support for scanned PDFs and PNG/JPEG input (feature `ocr`).
//!
//! The caller supplies the detection, recognition and dictionary model
//! files as paths; this crate never downloads anything and never bundles
//! models. For a scanned PDF every embedded image on a page with no text
//! layer is OCR'd individually, because `pdf_oxide`'s page-level helper
//! only reads the largest image and returns nothing on multi-tile pages.
//! A page that has a native text layer is never OCR'd.
//!
//! Provenance is recorded per page ([`Provenance::NativeText`],
//! [`Provenance::Ocr`] or [`Provenance::Fallback`]) and confidence per
//! region where the recognizer reports it. Markdown for an OCR page is
//! built from that page's OCR text, not from `pdf_oxide`'s layout pass.

use std::path::{Path, PathBuf};

use pdf_oxide::PdfDocument;
use pdf_oxide::geometry::Rect;
use pdf_oxide::ocr::{OcrConfig as EngineConfig, OcrEngine};

use crate::pdf;
use crate::{Bbox, Conversion, ConvertError, Kind, Note, Options, Page, Provenance, Region};

/// Minimum embedded-image area, in pixels, before a scanned PDF's image
/// is OCR'd. Smaller images are decorative (logos, rules, stamps) and
/// only add noise and cost. Named so the threshold is testable and
/// auditable.
pub const MIN_OCR_PIXEL_AREA: u64 = 100_000;

/// Caller-supplied OCR model paths. All three are required before any
/// OCR runs; [`OcrConfig::default`] sets none of them, and a conversion
/// that needs OCR then fails with [`ConvertError::Unsupported`] rather
/// than reaching the network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrConfig {
    /// Text-detection (det) model, e.g. `ch_PP-OCRv3_det.onnx`.
    pub det_model: Option<PathBuf>,
    /// Text-recognition (rec) model, e.g. `en_PP-OCRv5_mobile_rec.onnx`.
    pub rec_model: Option<PathBuf>,
    /// Character dictionary, e.g. `en_PP-OCRv5_dict.txt`.
    pub dict: Option<PathBuf>,
}

/// Convert one document with OCR available.
///
/// Same contract as [`crate::convert`], but pages without a text layer
/// and PNG/JPEG input are passed through OCR using the paths in `ocr`.
/// DOCX ignores the OCR configuration (it always has a text layer).
pub fn convert_with_ocr(
    input: &[u8],
    kind_hint: Option<Kind>,
    opts: &Options,
    ocr: &OcrConfig,
) -> Result<Conversion, ConvertError> {
    crate::check_input(input, opts)?;
    let kind = crate::detect(input, kind_hint)?;
    match kind {
        Kind::Pdf => convert_pdf(input, opts, ocr),
        Kind::Png | Kind::Jpeg => convert_image(input, kind, ocr),
        Kind::Docx => crate::docx::convert_docx(input, opts),
    }
}

fn engine_err(e: impl std::fmt::Display) -> ConvertError {
    ConvertError::Engine(e.to_string())
}

/// Build the OCR engine lazily, only when a page or image actually needs
/// it, so a native document never pays the model-load cost.
fn build_engine(ocr: &OcrConfig) -> Result<OcrEngine, ConvertError> {
    let det = require_path(&ocr.det_model, "detection model")?;
    let rec = require_path(&ocr.rec_model, "recognition model")?;
    let dict = require_path(&ocr.dict, "character dictionary")?;
    OcrEngine::new(det, rec, dict, EngineConfig::default()).map_err(engine_err)
}

fn require_path<'a>(path: &'a Option<PathBuf>, what: &str) -> Result<&'a Path, ConvertError> {
    path.as_deref().ok_or_else(|| ConvertError::Unsupported {
        reason: format!("OCR {what} path is not set; this crate never downloads models"),
    })
}

/// Is this embedded image too small to be document text?
fn skip_image(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) < MIN_OCR_PIXEL_AREA
}

fn convert_pdf(input: &[u8], opts: &Options, ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let doc = PdfDocument::from_bytes(input.to_vec()).map_err(engine_err)?;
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

    let mut engine: Option<OcrEngine> = None;
    let mut markdown_pages: Vec<String> = Vec::with_capacity(page_count);
    let mut pages: Vec<Page> = Vec::with_capacity(page_count);
    let mut dropped: Vec<Note> = Vec::new();
    let mut any_text = false;

    for index in 0..page_count {
        if has_native_text(&doc, index)? {
            let (page, markdown) = pdf::native_page(&doc, index)?;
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
            continue;
        }

        if engine.is_none() {
            engine = Some(build_engine(ocr)?);
        }
        let engine = engine
            .as_ref()
            .ok_or_else(|| ConvertError::Engine("OCR engine was not initialised".to_owned()))?;
        let (page, markdown, skipped) = ocr_page(&doc, index, engine)?;

        if skipped > 0 {
            dropped.push(Note {
                page: Some(index),
                message: format!(
                    "skipped {skipped} image(s) below the OCR minimum area ({MIN_OCR_PIXEL_AREA} px)"
                ),
            });
        }
        if markdown.trim().is_empty() {
            dropped.push(Note {
                page: Some(index),
                message: "page produced no OCR text".to_owned(),
            });
        } else {
            any_text = true;
            markdown_pages.push(markdown);
        }
        pages.push(page);
    }

    if !any_text {
        return Err(ConvertError::Unsupported {
            reason: "no extractable text: pages have no text layer and OCR produced nothing"
                .to_owned(),
        });
    }

    Ok(Conversion {
        kind: Kind::Pdf,
        markdown: markdown_pages.join("\n\n---\n\n"),
        pages,
        dropped,
    })
}

/// Does the page carry any native text? If so it is never OCR'd.
fn has_native_text(doc: &PdfDocument, index: usize) -> Result<bool, ConvertError> {
    let lines = doc.extract_text_lines(index).map_err(engine_err)?;
    Ok(lines.iter().any(|line| !line.text.trim().is_empty()))
}

/// OCR every embedded image on a page. Returns the page, its Markdown and
/// the number of images skipped for being below [`MIN_OCR_PIXEL_AREA`].
fn ocr_page(
    doc: &PdfDocument,
    index: usize,
    engine: &OcrEngine,
) -> Result<(Page, String, usize), ConvertError> {
    let images = doc.extract_images(index).map_err(engine_err)?;
    let (llx, lly, urx, ury) = doc.get_page_media_box(index).map_err(engine_err)?;
    let page_box = Bbox {
        x: llx,
        y: lly,
        width: urx - llx,
        height: ury - lly,
    };

    let mut regions: Vec<Region> = Vec::new();
    let mut text_parts: Vec<String> = Vec::new();
    let mut confidences: Vec<f32> = Vec::new();
    let mut skipped = 0usize;

    for image in &images {
        let (width, height) = (image.width(), image.height());
        if skip_image(width, height) {
            skipped += 1;
            continue;
        }

        let decoded = image.to_dynamic_image().map_err(engine_err)?;
        let output = engine.ocr_image(&decoded).map_err(engine_err)?;

        let wpx = width.max(1) as f32;
        let hpx = height.max(1) as f32;
        // A missing bbox means pdf_oxide could not place the image. The
        // identity matrix would map the image's unit square to a 1x1 pt
        // square, so fall back to the matrix that fills the media box.
        let matrix = if image.bbox().is_some() {
            image.matrix()
        } else {
            [
                page_box.width,
                0.0,
                0.0,
                page_box.height,
                page_box.x,
                page_box.y,
            ]
        };

        for span in &output.spans {
            confidences.push(span.confidence);
            regions.push(Region {
                text: span.text.clone(),
                bbox: Some(page_bbox(&span.bounding_rect(), wpx, hpx, matrix)),
                provenance: Provenance::Ocr,
                confidence: Some(span.confidence),
            });
        }

        let text = output.text_in_reading_order();
        if !text.trim().is_empty() {
            text_parts.push(text);
        }
    }

    let provenance = if regions.is_empty() {
        Provenance::Fallback
    } else {
        Provenance::Ocr
    };
    let confidence = mean(&confidences);
    let page = Page {
        index,
        width: None,
        height: None,
        regions,
        provenance,
        confidence,
    };
    Ok((page, text_parts.join("\n"), skipped))
}

fn convert_image(input: &[u8], kind: Kind, ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let engine = build_engine(ocr)?;
    let decoded = image::load_from_memory(input)
        .map_err(|e| ConvertError::Malformed(format!("could not decode image: {e}")))?;

    let output = engine.ocr_image(&decoded).map_err(engine_err)?;
    if output.spans.is_empty() {
        return Err(ConvertError::Unsupported {
            reason: "OCR produced no text for the image".to_owned(),
        });
    }

    let mut regions: Vec<Region> = Vec::with_capacity(output.spans.len());
    let mut confidences: Vec<f32> = Vec::with_capacity(output.spans.len());
    for span in &output.spans {
        let rect = span.bounding_rect();
        confidences.push(span.confidence);
        regions.push(Region {
            text: span.text.clone(),
            bbox: Some(Bbox {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            }),
            provenance: Provenance::Ocr,
            confidence: Some(span.confidence),
        });
    }

    let page = Page {
        index: 0,
        width: Some(decoded.width() as f32),
        height: Some(decoded.height() as f32),
        regions,
        provenance: Provenance::Ocr,
        confidence: mean(&confidences),
    };

    Ok(Conversion {
        kind,
        markdown: output.text_in_reading_order(),
        pages: vec![page],
        dropped: Vec::new(),
    })
}

/// Map an OCR span's image-pixel rectangle into page user space.
///
/// The image matrix maps the unit square (0..1, 0..1) to page user space,
/// not pixels, so the pixel rectangle is normalised first (`u = x / wpx`)
/// with its row flipped (`v = 1 - y / hpx`) because image rows run
/// top-down while the unit square runs bottom-up. Applying the matrix
/// then yields user space directly; the page origin is already in `m[4]`,
/// so it is not added again. The box is the axis-aligned hull of the four
/// transformed corners, which also handles rotation and flips. Output
/// matches native-text regions: PDF user space, origin bottom-left, `y`
/// at the box's bottom edge.
fn page_bbox(rect: &Rect, wpx: f32, hpx: f32, m: [f32; 6]) -> Bbox {
    let wpx = wpx.max(1.0);
    let hpx = hpx.max(1.0);
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y),
        (rect.x, rect.y + rect.height),
        (rect.x + rect.width, rect.y + rect.height),
    ];
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for (px, py) in corners {
        let u = px / wpx;
        let v = 1.0 - py / hpx;
        let x = m[0] * u + m[2] * v + m[4];
        let y = m[1] * u + m[3] * v + m[5];
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    Bbox {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

fn mean(values: &[f32]) -> Option<f32> {
    if values.is_empty() {
        None
    } else {
        Some(values.iter().sum::<f32>() / values.len() as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_images_are_skipped() {
        assert!(skip_image(48, 48), "a 48x48 logo is below the threshold");
        assert!(skip_image(300, 300), "90k px is still below 100k");
        assert!(!skip_image(1275, 1650), "a 150 dpi Letter scan is not");
        assert!(!skip_image(2550, 3300), "a 300 dpi Letter scan is not");
    }

    #[test]
    fn area_does_not_overflow_u32() {
        // u32::MAX * u32::MAX would overflow a u32; the guard must use u64.
        assert!(!skip_image(u32::MAX, u32::MAX));
    }

    #[test]
    fn threshold_is_a_named_positive_constant() {
        const { assert!(MIN_OCR_PIXEL_AREA >= 10_000) };
    }

    #[test]
    fn full_page_image_maps_its_top_left_pixel_to_the_page_top_left() {
        // A 1240x1754 px image filling a 612x792 pt page.
        let m = [612.0, 0.0, 0.0, 792.0, 0.0, 0.0];
        let bbox = page_bbox(&Rect::new(0.0, 0.0, 60.0, 60.0), 1240.0, 1754.0, m);
        assert!(bbox.x >= 0.0 && bbox.y >= 0.0, "{bbox:?}");
        assert!(
            bbox.x + bbox.width <= 612.0 && bbox.y + bbox.height <= 792.0,
            "{bbox:?}"
        );
        assert!(bbox.y > 700.0, "top-left pixel must map high, got {bbox:?}");
        assert!(bbox.x < 60.0, "left pixel must map left, got {bbox:?}");
    }

    #[test]
    fn offset_image_stays_inside_its_placement() {
        let m = [306.0, 0.0, 0.0, 396.0, 100.0, 200.0];
        let bbox = page_bbox(&Rect::new(0.0, 0.0, 1240.0, 1754.0), 1240.0, 1754.0, m);
        assert!((bbox.x - 100.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.y - 200.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.width - 306.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.height - 396.0).abs() < 0.5, "{bbox:?}");
    }

    #[test]
    fn tiled_top_half_has_a_larger_y_than_the_bottom_half() {
        // The tiled.pdf layout: top half placed at y=877, bottom at y=0.
        let top = page_bbox(
            &Rect::new(0.0, 0.0, 100.0, 100.0),
            1240.0,
            877.0,
            [1240.0, 0.0, 0.0, 877.0, 0.0, 877.0],
        );
        let bottom = page_bbox(
            &Rect::new(0.0, 0.0, 100.0, 100.0),
            1240.0,
            877.0,
            [1240.0, 0.0, 0.0, 877.0, 0.0, 0.0],
        );
        assert!(top.y > bottom.y, "top {top:?}, bottom {bottom:?}");
    }

    #[test]
    fn default_config_sets_no_model_paths() {
        let config = OcrConfig::default();
        assert!(config.det_model.is_none());
        assert!(config.rec_model.is_none());
        assert!(config.dict.is_none());
    }
}
