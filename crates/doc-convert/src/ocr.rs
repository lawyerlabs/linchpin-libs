//! OCR support for scanned PDFs and PNG/JPEG input (feature `ocr`).
//!
//! The caller supplies the ONNX Runtime library and the model files as paths;
//! this crate never downloads anything and never bundles models. The engine
//! takes one image and gives a [`Reading`]; nothing else here depends on it.
//! For a scanned PDF every embedded image on the page is OCR'd individually,
//! because a page can arrive as many tiles. On a page with a native text
//! layer, only images that the layer does not cover are OCR'd, such as a scan
//! with a typed Bates number or a photo of a receipt.
//!
//! Provenance is recorded per page ([`Provenance::NativeText`],
//! [`Provenance::Ocr`] or [`Provenance::Fallback`]) and confidence per
//! region where the recognizer reports it. Markdown for a scan is built
//! from its OCR text, not from `pdf_oxide`'s layout pass.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use image::{DynamicImage, ImageReader};
use pdf_oxide::PdfImageHandle;

use crate::docx::PictureText;
use crate::indra::{self, Engine};
use crate::pdf::{self, MIN_OCR_PIXEL_AREA};
use crate::{Bbox, Conversion, ConvertError, Kind, Note, Options, Page, Provenance, Region, block};

/// Caller-supplied OCR files. Both paths are required before any OCR runs;
/// [`OcrConfig::default`] sets none of them. A PDF page that needs OCR then
/// gets a dropped note, and a document without any other text fails with
/// [`ConvertError::Unsupported`]. The network is never used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrConfig {
    /// The ONNX Runtime shared library, version 1.19 or later. A process can
    /// load one library only.
    pub runtime_library: Option<PathBuf>,
    /// The directory with the files of `datalab-to/indra-tiny`. Only the
    /// version that this crate knows is accepted.
    pub model_dir: Option<PathBuf>,
    /// The number of processor threads for the models. Zero means one.
    pub threads: usize,
}

/// What an engine read on one image.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    pub markdown: String,
    /// The lines with text, in reading order.
    pub lines: Vec<ReadLine>,
    pub doubts: Doubts,
}

#[derive(Debug)]
pub(crate) struct ReadLine {
    pub text: String,
    /// In image pixels, with the origin at the top left.
    pub bbox: Bbox,
    pub confidence: f32,
}

/// The reasons why a person must check the text of an image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Doubts {
    /// Lines that were found but not read.
    pub unread: usize,
    /// Much of the text has low confidence.
    pub unclear: bool,
    /// The image can hold two pages side by side.
    pub two_pages: bool,
    /// The text is in columns.
    pub columns: bool,
}

impl Doubts {
    fn add(&mut self, other: Self) {
        self.unread += other.unread;
        self.unclear |= other.unclear;
        self.two_pages |= other.two_pages;
        self.columns |= other.columns;
    }

    fn messages(self) -> Vec<String> {
        let unread = (self.unread > 0).then(|| {
            format!(
                "{} line(s) in an image were found but not read",
                self.unread
            )
        });
        let notes = [
            (
                self.unclear,
                "text in an image can be handwritten or not clear: check the words",
            ),
            (
                self.two_pages,
                "an image can hold two pages: check the order of the text",
            ),
            (
                self.columns,
                "text in an image is in columns: check the order of the text",
            ),
        ];
        let notes = notes.into_iter().filter(|(applies, _)| *applies);
        unread
            .into_iter()
            .chain(notes.map(|(_, message)| message.to_owned()))
            .collect()
    }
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
    let mut conversion = match kind {
        Kind::Pdf => convert_pdf(input, opts, ocr),
        Kind::Png | Kind::Jpeg => convert_image(input, kind, ocr),
        Kind::Docx => convert_docx(input, ocr),
    }?;
    let mut blocks = conversion.pages.iter().flat_map(|page| &page.blocks);
    if blocks.any(|block| block.provenance == Provenance::Ocr) {
        conversion.ocr_engine = Some(indra::NAME);
    }
    Ok(conversion)
}

/// Decode a PNG or JPEG. The size is checked first.
fn decode(bytes: &[u8]) -> Result<DynamicImage, ConvertError> {
    let malformed =
        |e: &dyn std::fmt::Display| ConvertError::Malformed(format!("could not decode image: {e}"));
    let open = || ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let (w, h) = open()
        .map_err(|e| malformed(&e))?
        .into_dimensions()
        .map_err(|e| malformed(&e))?;
    indra::check_size(w, h)?;
    open()
        .map_err(|e| malformed(&e))?
        .decode()
        .map_err(|e| malformed(&e))
}

/// The OCR engine, built only when an image needs it, so a native document
/// never pays the model-load cost. It keeps the result of each image,
/// because a letterhead picture can be on every page.
struct Reader<'a> {
    config: &'a OcrConfig,
    engine: Option<Engine>,
    seen: HashMap<Vec<u8>, Rc<Reading>>,
}

/// The text of one image.
struct Read {
    output: Rc<Reading>,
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

    /// The engine. [`ConvertError::Unsupported`] means that a path is not set;
    /// any other error means that the library or a model did not load.
    fn engine(&mut self) -> Result<&mut Engine, ConvertError> {
        let engine = match self.engine.take() {
            Some(engine) => engine,
            None => {
                let library = require_path(&self.config.runtime_library, "runtime library")?;
                let models = require_path(&self.config.model_dir, "model directory")?;
                Engine::load(library, models, self.config.threads)?
            }
        };
        Ok(self.engine.insert(engine))
    }

    /// Read one image. `stored` is the image as the file holds it.
    fn read(
        &mut self,
        stored: Vec<u8>,
        decode: impl FnOnce() -> Result<DynamicImage, String>,
    ) -> Result<Read, String> {
        if let Some(output) = self.seen.get(&stored) {
            return Ok(Read {
                output: Rc::clone(output),
                repeated: true,
            });
        }
        let decoded = decode()?;
        let engine = self.engine().map_err(|e| e.to_string())?;
        let output = Rc::new(engine.read(&decoded).map_err(|e| e.to_string())?);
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
        let decoded = decode(bytes).map_err(|e| e.to_string())?;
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
        Ok(Some(PictureText {
            markdown: read.output.markdown.clone(),
            notes: read.output.doubts.messages(),
        }))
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
                for message in scan.doubts.messages() {
                    note(message);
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
    doubts: Doubts,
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
        doubts: Doubts::default(),
    };
    let mut texts: Vec<String> = Vec::new();

    for image in images {
        if skip_image(image.width, image.height) {
            scan.skipped += 1;
            continue;
        }
        let read = indra::check_size(image.width, image.height)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                let decoded = image.decode().map_err(|e| e.to_string())?;
                let stored = image.raw_compressed_bytes().map_err(|e| e.to_string())?;
                Ok((stored, decoded))
            })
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
        for line in &output.lines {
            scan.regions.push(Region {
                text: line.text.clone(),
                bbox: Some(page_bbox(&line.bbox, wpx, hpx, matrix)),
                provenance: Provenance::Ocr,
                confidence: Some(line.confidence),
            });
        }
        scan.doubts.add(output.doubts);
        if !output.markdown.trim().is_empty() {
            texts.push(output.markdown.clone());
        } else if !repeated {
            scan.silent += 1;
        }
    }
    scan.text = texts.join("\n\n");
    scan
}

fn convert_image(input: &[u8], kind: Kind, ocr: &OcrConfig) -> Result<Conversion, ConvertError> {
    let mut reader = Reader::new(ocr);
    let engine = reader.engine()?;
    let decoded = decode(input)?;
    let Reading {
        markdown,
        lines,
        doubts,
    } = engine.read(&decoded)?;
    let notes = doubts.messages();
    let Some(text) = block(markdown, Provenance::Ocr) else {
        let mut reason = "OCR produced no text for the image".to_owned();
        if let Some(note) = notes.first() {
            reason = format!("{reason}: {note}");
        }
        return Err(ConvertError::Unsupported { reason });
    };
    let confidences: Vec<f32> = lines.iter().map(|line| line.confidence).collect();
    let page = Page {
        index: 0,
        width: Some(decoded.width() as f32),
        height: Some(decoded.height() as f32),
        regions: lines
            .into_iter()
            .map(|line| Region {
                text: line.text,
                bbox: Some(line.bbox),
                provenance: Provenance::Ocr,
                confidence: Some(line.confidence),
            })
            .collect(),
        provenance: Provenance::Ocr,
        confidence: mean(&confidences),
        blocks: vec![text],
    };

    Ok(Conversion {
        kind,
        markdown: page.markdown(),
        pages: vec![page],
        dropped: notes
            .into_iter()
            .map(|message| Note {
                page: Some(0),
                message,
            })
            .collect(),
        ocr_engine: None,
    })
}

/// Map a line's image-pixel rectangle into page user space.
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
fn page_bbox(rect: &Bbox, wpx: f32, hpx: f32, m: [f32; 6]) -> Bbox {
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

    /// A box from the top left corner of an image.
    fn pixels(width: f32, height: f32) -> Bbox {
        Bbox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        }
    }

    #[test]
    fn each_doubt_has_one_note() {
        assert!(Doubts::default().messages().is_empty());
        let mut page = Doubts {
            unread: 2,
            columns: true,
            ..Doubts::default()
        };
        page.add(Doubts {
            unread: 1,
            two_pages: true,
            unclear: true,
            columns: true,
        });
        let messages = page.messages();
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert!(messages[0].starts_with("3 line(s)"));
    }

    #[test]
    fn a_huge_image_is_refused_before_it_is_decoded() {
        // A PNG header for 20000 x 20000 pixels, without any image data.
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13];
        png.extend(b"IHDR");
        png.extend([0, 0, 0x4E, 0x20, 0, 0, 0x4E, 0x20, 8, 0, 0, 0, 0]);
        let crc = png[12..].iter().fold(u32::MAX, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte), |c, _| {
                if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                }
            })
        });
        png.extend((!crc).to_be_bytes());
        png.extend([0, 0, 0, 0, b'I', b'D', b'A', b'T']);
        let result = decode(&png);
        assert!(
            matches!(result, Err(ConvertError::LimitExceeded { .. })),
            "{result:?}"
        );
    }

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
        let bbox = page_bbox(&pixels(60.0, 60.0), 1240.0, 1754.0, m);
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
        let bbox = page_bbox(&pixels(1240.0, 1754.0), 1240.0, 1754.0, m);
        assert!((bbox.x - 100.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.y - 200.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.width - 306.0).abs() < 0.5, "{bbox:?}");
        assert!((bbox.height - 396.0).abs() < 0.5, "{bbox:?}");
    }

    #[test]
    fn tiled_top_half_has_a_larger_y_than_the_bottom_half() {
        // The tiled.pdf layout: top half placed at y=877, bottom at y=0.
        let top = page_bbox(
            &pixels(100.0, 100.0),
            1240.0,
            877.0,
            [1240.0, 0.0, 0.0, 877.0, 0.0, 877.0],
        );
        let bottom = page_bbox(
            &pixels(100.0, 100.0),
            1240.0,
            877.0,
            [1240.0, 0.0, 0.0, 877.0, 0.0, 0.0],
        );
        assert!(top.y > bottom.y, "top {top:?}, bottom {bottom:?}");
    }

    #[test]
    fn default_config_sets_no_paths() {
        let config = OcrConfig::default();
        assert!(config.runtime_library.is_none());
        assert!(config.model_dir.is_none());
    }
}
