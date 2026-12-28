//! OCR support for scanned PDFs and PNG/JPEG input (feature `ocr`).
//!
//! The caller supplies the detection, recognition and dictionary model
//! files as paths; this crate never downloads anything and never bundles
//! models. For a scanned PDF every embedded image on the page is OCR'd
//! individually, because `pdf_oxide`'s page-level helper only reads the
//! largest image and returns nothing on multi-tile pages. On a page with
//! a native text layer, only images that the layer does not cover are OCR'd,
//! such as a scan with a typed Bates number or a photo of a receipt.
//!
//! Provenance is recorded per page ([`Provenance::NativeText`],
//! [`Provenance::Ocr`] or [`Provenance::Fallback`]) and confidence per
//! region where the recognizer reports it. Markdown for a scan is built
//! from its OCR text, not from `pdf_oxide`'s layout pass.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pdf_oxide::PdfImageHandle;
use pdf_oxide::geometry::Rect;
use pdf_oxide::ocr::{OcrConfig as EngineConfig, OcrEngine, OcrOutput};

use crate::pdf::{self, MIN_OCR_PIXEL_AREA};
use crate::{Bbox, Conversion, ConvertError, Kind, Note, Options, Page, Provenance, Region, block};

/// Caller-supplied OCR model paths. All three are required before any
/// OCR runs; [`OcrConfig::default`] sets none of them. A PDF page that
/// needs OCR then gets a dropped note, and a document without any other
/// text fails with [`ConvertError::Unsupported`]. The network is never used.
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
/// Same contract as [`crate::convert`], but scanned pages and PNG/JPEG
/// input are passed through OCR using the paths in `ocr`.
/// OCR also reads the pictures in a DOCX and on a typed PDF page. Their text
/// is in [`crate::Block`]s of its own with [`Provenance::Ocr`].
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
        Kind::Docx => convert_docx(input, ocr),
    }
}

fn engine_err(e: impl std::fmt::Display) -> ConvertError {
    ConvertError::Engine(e.to_string())
}

/// The OCR engine, built only when an image needs it, so a native document
/// never pays the model-load cost. It keeps the result of each image,
/// because a letterhead picture can be on every page.
struct Reader<'a> {
    config: &'a OcrConfig,
    engine: Option<OcrEngine>,
    seen: HashMap<Vec<u8>, Rc<OcrOutput>>,
}

/// The text of one image.
struct Read {
    output: Rc<OcrOutput>,
    /// The same image was read before in this document.
    repeated: bool,
}

impl<'a> Reader<'a> {
    fn new(config: &'a OcrConfig) -> Self {
        Self {
            config,
            engine: None,
            seen: HashMap::new(),
        }
    }

    /// The engine. [`ConvertError::Unsupported`] means that a model path is
    /// not set; any other error means that a model did not load.
    fn engine(&mut self) -> Result<&OcrEngine, ConvertError> {
        let engine = match self.engine.take() {
            Some(engine) => engine,
            None => {
                let det = require_path(&self.config.det_model, "detection model")?;
                let rec = require_path(&self.config.rec_model, "recognition model")?;
                let dict = require_path(&self.config.dict, "character dictionary")?;
                OcrEngine::new(det, rec, dict, EngineConfig::default()).map_err(engine_err)?
            }
        };
        Ok(self.engine.insert(engine))
    }

    /// Read one image. `stored` is the image as the file holds it.
    fn read(
        &mut self,
        stored: Vec<u8>,
        decode: impl FnOnce() -> Result<image::DynamicImage, String>,
    ) -> Result<Read, String> {
        if let Some(output) = self.seen.get(&stored) {
            return Ok(Read {
                output: Rc::clone(output),
                repeated: true,
            });
        }
        let decoded = decode()?;
        let engine = self.engine().map_err(|e| e.to_string())?;
        let output = Rc::new(engine.ocr_image(&decoded).map_err(|e| e.to_string())?);
        self.seen.insert(stored, Rc::clone(&output));
        Ok(Read {
            output,
            repeated: false,
        })
    }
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

fn convert_docx(input: &[u8], ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let mut reader = Reader::new(ocr);
    let mut fatal = None;
    let mut read = |bytes: &[u8]| {
        let decoded = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
        if skip_image(decoded.width(), decoded.height()) {
            return Ok(None);
        }
        if let Err(e) = reader.engine() {
            let message = e.to_string();
            if !matches!(e, ConvertError::Unsupported { .. }) {
                fatal = Some(e);
            }
            return Err(message);
        }
        let read = reader.read(bytes.to_vec(), || Ok(decoded))?;
        Ok(Some(read.output.text_in_reading_order()))
    };
    let conversion = crate::docx::convert_docx(input, Some(&mut read));
    match fatal {
        Some(e) => Err(e),
        None => conversion,
    }
}

fn convert_pdf(input: &[u8], opts: &Options, ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let (doc, page_count) = pdf::open(input, opts)?;
    let mut reader = Reader::new(ocr);
    let mut pages: Vec<Page> = Vec::with_capacity(page_count);
    let mut dropped: Vec<Note> = Vec::new();

    for index in 0..page_count {
        let mut note = |message: String| {
            dropped.push(Note {
                page: Some(index),
                message,
            });
        };
        let mut page = pdf::native_page(&doc, index)?;
        let typed = pdf::has_text(&page);
        let images = pdf::unread_images(&doc, &page).unwrap_or_else(|e| {
            note(format!("images on the page could not be checked: {e}"));
            Vec::new()
        });
        if typed && images.is_empty() {
            pages.push(page);
            continue;
        }

        match reader.engine().map(|_| ()) {
            Ok(()) => {
                let scan = read_images(&images, &mut reader);
                if scan.skipped > 0 {
                    note(format!(
                        "skipped {} image(s) below the OCR minimum area ({MIN_OCR_PIXEL_AREA} px)",
                        scan.skipped
                    ));
                }
                for failure in &scan.failures {
                    note(format!("an image on the page could not be read: {failure}"));
                }
                if typed && scan.silent > 0 {
                    note(format!("{} image(s) produced no OCR text", scan.silent));
                }
                add_scan(&mut page, scan);
                if !pdf::has_text(&page) {
                    note("page produced no OCR text".to_owned());
                }
            }
            Err(ConvertError::Unsupported { reason }) => {
                note(format!("page needs OCR, which did not run: {reason}"));
            }
            Err(e) => return Err(e),
        }
        if !pdf::has_text(&page) {
            page.provenance = Provenance::Fallback;
        }
        pages.push(page);
    }

    pdf::finish(
        pages,
        dropped,
        "no extractable text: pages have no text layer and OCR produced nothing",
    )
}

/// The text read from the images of one page.
struct Scan {
    regions: Vec<Region>,
    text: String,
    /// Images below [`MIN_OCR_PIXEL_AREA`].
    skipped: usize,
    /// Images without text. An image that repeats counts once in a document.
    silent: usize,
    /// One reason for each image that could not be decoded or read.
    failures: Vec<String>,
}

/// Add the text of the images to a page that can already hold native text.
///
/// A native line that the scan also shows is left out, so that a short
/// searchable layer does not appear twice. On a typed page the text of the
/// pictures comes last. A stamp on a scan goes by its place on the page.
fn add_scan(page: &mut Page, scan: Scan) {
    if scan.regions.is_empty() {
        return;
    }
    let seen: Vec<String> = scan.regions.iter().map(|r| normalised(&r.text)).collect();
    let native = std::mem::take(&mut page.regions);
    let native_count = native.len();
    let native_chars: usize = native.iter().map(|r| pdf::char_count(&r.text)).sum();
    let kept: Vec<Region> = native
        .into_iter()
        .filter(|region| !seen.contains(&normalised(&region.text)))
        .collect();
    // Only the unchanged layout pass has headings, so keep it when it can stay.
    let native_block = if kept.len() == native_count {
        page.blocks.pop()
    } else {
        let lines: Vec<&str> = kept.iter().map(|region| region.text.trim()).collect();
        block(lines.join("\n"), Provenance::NativeText)
    };
    let scan_block = block(scan.text, Provenance::Ocr);

    let confidences: Vec<f32> = scan.regions.iter().filter_map(|r| r.confidence).collect();
    page.confidence = mean(&confidences);
    page.provenance = Provenance::Ocr;
    let native_first = native_chars >= pdf::MIN_COVERING_CHARS || top(&kept) > top(&scan.regions);
    let (blocks, regions) = if native_first {
        ([native_block, scan_block], [kept, scan.regions])
    } else {
        ([scan_block, native_block], [scan.regions, kept])
    };
    page.blocks = blocks.into_iter().flatten().collect();
    page.regions = regions.into_iter().flatten().collect();
}

/// The highest edge of the regions, in PDF user space (`y` goes up).
fn top(regions: &[Region]) -> f32 {
    regions
        .iter()
        .filter_map(|region| region.bbox.as_ref())
        .map(|bbox| bbox.y + bbox.height)
        .fold(f32::MIN, f32::max)
}

fn normalised(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// OCR the images of one page. One bad image does not stop the rest.
fn read_images(images: &[PdfImageHandle<'_>], reader: &mut Reader<'_>) -> Scan {
    let mut scan = Scan {
        regions: Vec::new(),
        text: String::new(),
        skipped: 0,
        silent: 0,
        failures: Vec::new(),
    };
    let mut texts: Vec<String> = Vec::new();

    for image in images {
        if skip_image(image.width, image.height) {
            scan.skipped += 1;
            continue;
        }
        let read = image
            .decode()
            .and_then(|decoded| Ok((image.raw_compressed_bytes()?, decoded)))
            .map_err(|e| e.to_string())
            .and_then(|(stored, decoded)| {
                let decode = || decoded.to_dynamic_image().map_err(|e| e.to_string());
                Ok((reader.read(stored, decode)?, decoded.matrix()))
            });
        let (Read { output, repeated }, matrix) = match read {
            Ok(read) => read,
            Err(e) => {
                scan.failures.push(e);
                continue;
            }
        };

        let wpx = image.width.max(1) as f32;
        let hpx = image.height.max(1) as f32;
        for span in &output.spans {
            scan.regions.push(Region {
                text: span.text.clone(),
                bbox: Some(page_bbox(&span.bounding_rect(), wpx, hpx, matrix)),
                provenance: Provenance::Ocr,
                confidence: Some(span.confidence),
            });
        }
        let text = output.text_in_reading_order();
        if !text.trim().is_empty() {
            texts.push(text);
        } else if !repeated {
            scan.silent += 1;
        }
    }
    scan.text = texts.join("\n");
    scan
}

fn convert_image(input: &[u8], kind: Kind, ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let mut reader = Reader::new(ocr);
    let engine = reader.engine()?;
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
        blocks: block(output.text_in_reading_order(), Provenance::Ocr)
            .into_iter()
            .collect(),
    };

    Ok(Conversion {
        kind,
        markdown: page.markdown(),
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
