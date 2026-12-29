//! OCR with the real models. The models and ONNX Runtime are not in Git, so
//! the tests that need them are ignored by default. To run them:
//!
//! ```text
//! python3 crates/doc-convert/tests/fixtures/make_ocr_fixtures.py
//! DOC_CONVERT_ORT_LIBRARY=<ONNX Runtime library> \
//! DOC_CONVERT_INDRA_MODELS=<directory of datalab-to/indra-tiny> \
//!     cargo test --release -p doc-convert --features ocr -- --ignored
//! ```

use std::io::Cursor;
use std::path::PathBuf;

use doc_convert::{Conversion, ConvertError, Kind, OcrConfig, Provenance, convert_with_ocr};
use image::{GrayImage, ImageFormat, Luma};

use super::{defaults, fixture, noted_pages};

fn models() -> OcrConfig {
    let path = |name: &str| {
        let value = std::env::var_os(name).unwrap_or_else(|| panic!("set {name}"));
        Some(PathBuf::from(value))
    };
    OcrConfig {
        runtime_library: path("DOC_CONVERT_ORT_LIBRARY"),
        model_dir: path("DOC_CONVERT_INDRA_MODELS"),
        threads: 4,
    }
}

/// A fixture that `make_ocr_fixtures.py` writes.
fn ocr_fixture(name: &str) -> Vec<u8> {
    fixture(&format!("out/{name}"))
}

fn page(name: &str) -> GrayImage {
    image::load_from_memory(&fixture(name))
        .expect("a page image")
        .into_luma8()
}

fn read(page: &GrayImage) -> Conversion {
    let mut png = Cursor::new(Vec::new());
    page.write_to(&mut png, ImageFormat::Png).expect("a PNG");
    convert_with_ocr(png.get_ref(), None, &defaults(), &models()).expect("the page is read")
}

const LEDGER: [&str; 6] = [
    "<th>Date</th><th>Description</th><th>Charge</th><th>Payment</th><th>Balance</th>",
    "<td>2025-01-01</td><td>Rent</td><td>2,184.08</td><td></td><td>2,184.08</td>",
    "<td>2025-01-10</td><td>Payment by e-transfer</td><td></td><td>1,090.76</td><td>1,093.32</td>",
    "<td>2025-01-19</td><td>Late fee</td><td>405.57</td><td></td><td>1,498.89</td>",
    "<td>2025-01-28</td><td>Key deposit</td><td>75.83</td><td></td><td>1,574.72</td>",
    "<td>2025-02-06</td><td>Repair credit</td><td></td><td>392.99</td><td>1,181.73</td>",
];

/// The page as a scanner sees it when the paper lies at an angle.
fn tilted(page: &GrayImage, degrees: f32) -> GrayImage {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (page.width() as f32 / 2.0, page.height() as f32 / 2.0);
    GrayImage::from_fn(page.width(), page.height(), |x, y| {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        let at = (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
        image::imageops::interpolate_bilinear(page, at.0, at.1).unwrap_or(Luma([255]))
    })
}

/// Read a page that must have no notes.
fn read_clean(page: &GrayImage) -> Conversion {
    let out = read(page);
    assert!(out.dropped.is_empty(), "{:?}", out.dropped);
    out
}

#[test]
#[ignore = "needs the models"]
fn ocr_reads_a_page_the_same_at_every_tilt_and_turn() {
    let image = page("page_paragraphs.png");
    let words = |page: &Conversion| -> Vec<String> {
        page.markdown
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    let level = words(&read_clean(&image));
    let numbers: Vec<&str> = level
        .windows(2)
        .filter(|w| w[1] == "On")
        .map(|w| w[0].as_str())
        .collect();
    assert_eq!(
        numbers,
        ["1.", "2.", "3.", "4.", "5.", "6.", "7.", "8.", "9."]
    );
    assert!(level.windows(2).any(|w| w == ["Benoît", "Côté,"]));
    for degrees in [-3.0, -2.0, -1.0, -0.5, 0.3, 0.6, 1.0, 1.3, 2.0, 3.0] {
        let page = read_clean(&tilted(&image, degrees));
        assert_eq!(words(&page), level, "tilt of {degrees} degrees");
    }
    for (turn, turned) in [
        (90, image::imageops::rotate90(&image)),
        (180, image::imageops::rotate180(&image)),
        (270, image::imageops::rotate270(&image)),
    ] {
        assert_eq!(words(&read_clean(&turned)), level, "turn of {turn} degrees");
    }
}

#[test]
#[ignore = "needs the models"]
fn ocr_keeps_every_cell_of_a_tilted_ledger() {
    let image = page("page_ledger.png");
    for degrees in [-3.0, -1.0, 0.0, 0.6, 1.3, 3.0] {
        let text = read_clean(&tilted(&image, degrees)).markdown;
        let rows: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("<tr>")?.strip_suffix("</tr>"))
            .collect();
        assert_eq!(rows, LEDGER, "tilt of {degrees} degrees");
    }
}

#[test]
#[ignore = "needs the models"]
fn two_pages_in_one_image_get_a_note() {
    let one = page("page_paragraphs.png");
    let (w, h) = one.dimensions();
    let both = GrayImage::from_fn(2 * w, h, |x, y| *one.get_pixel(x % w, y));
    let out = read(&both);
    let [note] = out.dropped.as_slice() else {
        panic!("expected one note, got {:?}", out.dropped);
    };
    assert_eq!(note.page, Some(0));
    assert!(note.message.contains("two pages"), "{note:?}");
}

#[test]
fn a_wrong_library_path_is_an_engine_error() {
    let config = OcrConfig {
        runtime_library: Some("no-such-library".into()),
        model_dir: Some("no-such-directory".into()),
        threads: 1,
    };
    let result = convert_with_ocr(&fixture("page_ledger.png"), None, &defaults(), &config);
    assert!(matches!(result, Err(ConvertError::Engine(_))), "{result:?}");
}

/// Assert every region bbox lies inside the media box (small tolerance).
fn assert_regions_in_page(out: &Conversion, page_w: f32, page_h: f32) {
    let tol = 2.0;
    for region in &out.pages[0].regions {
        let Some(b) = region.bbox.as_ref() else {
            continue;
        };
        assert!(
            b.x >= -tol
                && b.y >= -tol
                && b.x + b.width <= page_w + tol
                && b.y + b.height <= page_h + tol,
            "region {:?} bbox {b:?} outside {}x{}",
            region.text,
            page_w,
            page_h
        );
    }
}

/// The bbox of the first region whose text contains `needle`.
fn bbox_of<'a>(out: &'a Conversion, needle: &str) -> &'a doc_convert::Bbox {
    out.pages[0]
        .regions
        .iter()
        .find(|r| r.text.contains(needle))
        .and_then(|r| r.bbox.as_ref())
        .unwrap_or_else(|| {
            panic!(
                "no region containing {needle:?} in {:?}",
                out.pages[0]
                    .regions
                    .iter()
                    .map(|r| &r.text)
                    .collect::<Vec<_>>()
            )
        })
}

#[test]
#[ignore = "needs the models"]
fn scanned_pdf_is_ocrd() {
    let cfg = models();
    let bytes = ocr_fixture("scan.pdf");
    let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("scan.pdf OCR");
    assert_eq!(out.kind, Kind::Pdf);
    assert_eq!(out.pages[0].provenance, Provenance::Ocr);
    assert!(!out.markdown.trim().is_empty());
    // Reading order: the heading precedes the consideration clause.
    let pos = |needle: &str| {
        out.markdown
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?} in:\n{}", out.markdown))
    };
    assert!(pos("SAMPLE") < pos("Consideration"));

    // Boxes must sit inside the media box, and the heading above the
    // signature line (PDF user space, origin bottom-left, y upward).
    assert_regions_in_page(&out, 595.2, 841.92);
    let top = bbox_of(&out, "SAMPLE");
    let bottom = bbox_of(&out, "Signed");
    assert!(
        top.y > bottom.y,
        "heading y {} must exceed signature y {}",
        top.y,
        bottom.y
    );
}

#[test]
#[ignore = "needs the models"]
fn two_tile_page_recognises_both_tiles() {
    let cfg = models();
    let bytes = ocr_fixture("tiled.pdf");
    let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("tiled.pdf OCR");
    assert_eq!(out.pages[0].provenance, Provenance::Ocr);
    // Both halves carry distinct text; each must be recognised.
    for needle in ["Holdings", "terminated"] {
        assert!(
            out.markdown.contains(needle),
            "missing {needle:?} (a tile was not OCR'd) in:\n{}",
            out.markdown
        );
    }

    assert_regions_in_page(&out, 1240.0, 1754.0);
    let top = bbox_of(&out, "SAMPLE");
    let bottom = bbox_of(&out, "Signed");
    assert!(
        top.y > bottom.y,
        "heading y {} must exceed signature y {}",
        top.y,
        bottom.y
    );
}

#[test]
#[ignore = "needs the models"]
fn a_typed_stamp_does_not_hide_the_scan() {
    let cfg = models();
    let (plain, stamped) = (ocr_fixture("scan.pdf"), ocr_fixture("stamped.pdf"));
    let plain = convert_with_ocr(&plain, None, &defaults(), &cfg).expect("scan.pdf OCR");
    let out = convert_with_ocr(&stamped, None, &defaults(), &cfg).expect("stamped.pdf OCR");
    let page = &out.pages[0];
    assert_eq!(page.provenance, Provenance::Ocr);
    assert!(out.markdown.contains("Consideration"), "{}", out.markdown);
    // The stamp is at the foot, so it comes after the text of the scan.
    assert!(
        out.markdown.trim_end().ends_with("ABC000123"),
        "{}",
        out.markdown
    );
    assert_eq!(page.regions.len(), plain.pages[0].regions.len() + 1);
    let stamp = page.regions.last().expect("stamp region");
    assert_eq!(stamp.provenance, Provenance::NativeText);
    assert!(out.dropped.is_empty(), "{:?}", out.dropped);
}

/// The text of a picture is read, and stays apart from the typed text.
fn assert_receipt_is_apart(out: &Conversion) {
    let [typed, picture] = out.pages[0].blocks.as_slice() else {
        panic!("expected two blocks, got {:?}", out.pages[0].blocks);
    };
    assert_eq!(typed.provenance, Provenance::NativeText);
    assert!(typed.markdown.contains("The Tenant paid"), "{typed:?}");
    assert!(!typed.markdown.contains("RECEIPT"), "{typed:?}");
    assert_eq!(picture.provenance, Provenance::Ocr);
    assert!(picture.markdown.contains("RECEIPT"), "{picture:?}");
    assert_eq!(out.pages[0].provenance, Provenance::Ocr);
    assert!(out.dropped.is_empty(), "{:?}", out.dropped);
}

#[test]
#[ignore = "needs the models"]
fn a_picture_on_a_typed_page_is_read() {
    let cfg = models();
    for name in ["receipt.pdf", "receipt.docx"] {
        let bytes = ocr_fixture(name);
        let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect(name);
        assert_receipt_is_apart(&out);
    }
}

#[test]
fn a_docx_without_models_keeps_its_text() {
    let out = convert_with_ocr(
        &fixture("picture.docx"),
        None,
        &defaults(),
        &OcrConfig::default(),
    )
    .expect("the document has typed text");
    assert!(out.markdown.contains("The receipt is below."));
    assert_eq!(noted_pages(&out), [None], "{:?}", out.dropped);
}

#[test]
fn missing_models_do_not_lose_the_typed_pages() {
    let out = convert_with_ocr(
        &fixture("scans.pdf"),
        None,
        &defaults(),
        &OcrConfig::default(),
    )
    .expect("page 1 is typed text");
    assert!(out.markdown.contains("typed text"));
    assert_eq!(noted_pages(&out), [Some(1), Some(2)], "{:?}", out.dropped);
    assert!(out.dropped[0].message.contains("path is not set"));
    assert_eq!(out.pages[1].provenance, Provenance::Fallback);
}

#[test]
#[ignore = "needs the models"]
fn png_input_is_ocrd() {
    let cfg = models();
    let bytes = ocr_fixture("invoice.png");
    let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("invoice.png OCR");
    assert_eq!(out.kind, Kind::Png);
    assert_eq!(out.pages[0].provenance, Provenance::Ocr);
    assert!(!out.markdown.trim().is_empty());
    assert!(
        out.ocr_engine
            .is_some_and(|name| name.starts_with("Indra Tiny "))
    );
}

#[test]
fn text_layer_pdf_is_never_ocrd() {
    // A bogus model set: if the text page were routed to OCR, loading
    // the models would fail. Success with NativeText proves it was not.
    let cfg = OcrConfig {
        runtime_library: Some("/nonexistent/library".into()),
        model_dir: Some("/nonexistent/models".into()),
        threads: 1,
    };
    let out = convert_with_ocr(&fixture("text.pdf"), None, &defaults(), &cfg).expect("text.pdf");
    assert!(
        out.pages
            .iter()
            .all(|p| p.provenance == Provenance::NativeText),
        "a text-layer page must stay native"
    );
}

#[test]
#[ignore = "needs the models"]
fn tiny_image_is_skipped_not_ocrd() {
    let cfg = models();
    let bytes = ocr_fixture("tiny.pdf");
    let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("tiny.pdf OCR");
    assert!(
        out.dropped
            .iter()
            .any(|n| n.message.contains("below the OCR minimum area")),
        "expected a skip note, got {:?}",
        out.dropped
    );
    assert!(
        !out.markdown.contains("ACMELOGO"),
        "the tiny logo must not be OCR'd, got:\n{}",
        out.markdown
    );
}

#[test]
fn ocr_without_model_paths_is_unsupported() {
    // The default config sets no paths, so an image must fail.
    let bytes = fixture("page_ledger.png");
    let err =
        convert_with_ocr(&bytes, None, &defaults(), &OcrConfig::default()).expect_err("no models");
    assert!(matches!(err, ConvertError::Unsupported { .. }), "got {err}");
}
