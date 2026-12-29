//! Integration tests for doc-convert L1 (native PDF + DOCX).
//! Fixtures are synthetic; see tests/fixtures/make_fixtures.py.

#[cfg(feature = "ocr-indra")]
mod indra;

use doc_convert::{ConvertError, Kind, Options, convert};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

fn defaults() -> Options {
    Options::default()
}

#[test]
fn text_pdf_yields_markdown_in_source_order() {
    let out = convert(&fixture("text.pdf"), None, &defaults()).expect("text.pdf");
    assert_eq!(out.kind, Kind::Pdf);
    assert_eq!(out.pages.len(), 2);
    let pos = |needle: &str| {
        out.markdown
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?}"))
    };
    assert!(pos("Sample Holdings Inc") < pos("John Q. Sample"));
    assert!(pos("John Q. Sample") < pos("$4,250.00"));
    assert!(pos("$4,250.00") < pos("Second page body text"));
    assert!(
        out.pages
            .iter()
            .all(|p| p.provenance == doc_convert::Provenance::NativeText)
    );
    assert!(
        out.pages[0]
            .regions
            .iter()
            .any(|r| r.text.contains("Sample Holdings Inc"))
    );
}

#[test]
fn text_pdf_heading_is_a_markdown_heading() {
    let out = convert(&fixture("text.pdf"), None, &defaults()).expect("text.pdf");
    let heading_lines: Vec<&str> = out
        .markdown
        .lines()
        .filter(|l| l.starts_with('#'))
        .collect();
    assert!(
        heading_lines.iter().any(|l| l.contains("Sample Agreement")),
        "expected a Markdown heading for the 24pt line, got: {heading_lines:?}"
    );
    assert!(
        !heading_lines.iter().any(|l| l.contains("Sample Holdings")),
        "body text must not become a heading"
    );
}

#[test]
fn empty_pdf_is_not_an_empty_success() {
    let err = convert(&fixture("empty.pdf"), None, &defaults()).expect_err("empty.pdf");
    assert!(matches!(err, ConvertError::Unsupported { .. }), "got {err}");
}

#[test]
fn truncated_pdf_errors_without_panic() {
    let bytes = fixture("text.pdf");
    let cut = &bytes[..bytes.len() / 2];
    let err = convert(cut, None, &defaults()).expect_err("truncated pdf");
    assert!(
        matches!(
            err,
            ConvertError::Malformed(_) | ConvertError::Engine(_) | ConvertError::Unsupported { .. }
        ),
        "got {err}"
    );
}

#[test]
fn garbage_bytes_are_unsupported() {
    let err = convert(b"not a document at all", None, &defaults()).expect_err("garbage");
    assert!(matches!(err, ConvertError::Unsupported { .. }), "got {err}");
}

#[test]
fn image_input_is_unsupported_without_ocr() {
    let err = convert(
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0],
        None,
        &defaults(),
    )
    .expect_err("png");
    assert!(matches!(err, ConvertError::Unsupported { .. }), "got {err}");
}

#[test]
fn oversized_input_is_a_limit_error() {
    let opts = Options {
        max_input_bytes: 10,
        ..Options::default()
    };
    let err = convert(&fixture("text.pdf"), None, &opts).expect_err("oversized");
    assert!(
        matches!(err, ConvertError::LimitExceeded { .. }),
        "got {err}"
    );
}

#[test]
fn docx_yields_heading_lists_and_table() {
    let out = convert(&fixture("doc.docx"), None, &defaults()).expect("doc.docx");
    assert_eq!(out.kind, Kind::Docx);
    assert!(
        out.markdown
            .lines()
            .any(|l| l.starts_with('#') && l.contains("Sample Memorandum")),
        "expected heading, got:\n{}",
        out.markdown
    );
    assert!(out.markdown.contains("First bullet item"));
    assert!(out.markdown.contains("Second bullet item"));
    assert!(out.markdown.contains("First numbered item"));
    // Table: header + 2 rows, 2 columns.
    let table_lines: Vec<&str> = out
        .markdown
        .lines()
        .filter(|l| l.trim_start().starts_with('|'))
        .collect();
    assert!(
        table_lines.len() >= 3,
        "expected >= 3 table rows, got:\n{}",
        out.markdown
    );
    assert!(
        table_lines
            .iter()
            .any(|l| l.contains("Item") && l.contains("Amount"))
    );
    assert!(
        table_lines
            .iter()
            .any(|l| l.contains("Consulting") && l.contains("150.00"))
    );
}

#[test]
fn oversize_docx_is_rejected_not_truncated() {
    let err = convert(&fixture("oversize.docx"), None, &defaults()).expect_err("oversize.docx");
    assert!(
        matches!(
            err,
            ConvertError::LimitExceeded { .. } | ConvertError::Engine(_)
        ),
        "got {err}"
    );
}

/// The zero-based pages that have a dropped note.
fn noted_pages(out: &doc_convert::Conversion) -> Vec<Option<usize>> {
    out.dropped.iter().map(|note| note.page).collect()
}

#[test]
fn an_unread_image_is_reported_even_under_typed_text() {
    let out = convert(&fixture("scans.pdf"), None, &defaults()).expect("scans.pdf");
    // Page 1 is text. Page 2 has no text. Page 3 has only a typed stamp.
    assert_eq!(noted_pages(&out), [Some(1), Some(2)], "{:?}", out.dropped);
    assert!(out.markdown.contains("ABC000123"), "{}", out.markdown);
}

#[test]
fn each_page_carries_its_own_markdown() {
    let out = convert(&fixture("scans.pdf"), None, &defaults()).expect("scans.pdf");
    assert!(out.pages[0].markdown().contains("typed text"));
    assert!(out.pages[1].blocks.is_empty());
    let joined: Vec<String> = out
        .pages
        .iter()
        .map(doc_convert::Page::markdown)
        .filter(|markdown| !markdown.trim().is_empty())
        .collect();
    assert_eq!(out.markdown, joined.join("\n\n---\n\n"));
}

#[test]
fn clean_documents_have_no_notes() {
    for name in ["text.pdf", "doc.docx"] {
        let out = convert(&fixture(name), None, &defaults()).expect(name);
        assert!(out.dropped.is_empty(), "{name}: {:?}", out.dropped);
    }
}

#[test]
fn locked_pdf_needs_a_password() {
    let err = convert(&fixture("locked.pdf"), None, &defaults()).expect_err("locked.pdf");
    assert!(matches!(err, ConvertError::PasswordRequired), "got {err}");
}

#[test]
fn a_tracked_deletion_is_left_out_and_reported() {
    let out = convert(&fixture("tracked.docx"), None, &defaults()).expect("tracked.docx");
    assert!(out.markdown.contains("$4,900.00"), "{}", out.markdown);
    assert!(!out.markdown.contains("$4,250.00"), "{}", out.markdown);
    assert_eq!(noted_pages(&out), [None], "{:?}", out.dropped);
    assert_eq!(out.pages[0].markdown(), out.markdown);
}

#[test]
fn a_picture_in_a_docx_is_reported() {
    let out = convert(&fixture("picture.docx"), None, &defaults()).expect("picture.docx");
    assert!(out.markdown.contains("The receipt is below."));
    assert_eq!(noted_pages(&out), [None], "{:?}", out.dropped);
}

#[test]
fn hint_mismatch_is_malformed() {
    let err = convert(&fixture("text.pdf"), Some(Kind::Docx), &defaults()).expect_err("hint");
    assert!(matches!(err, ConvertError::Malformed(_)), "got {err}");
}

// ---------------------------------------------------------------------------
// L2: OCR (feature `ocr`). Skips gracefully when the provisioned models or
// the synthetic OCR fixtures are absent, printing the reason rather than
// failing. Regenerate fixtures with tests/fixtures/make_ocr_fixtures.py.
// ---------------------------------------------------------------------------

#[cfg(feature = "ocr")]
mod ocr {
    use super::*;
    use doc_convert::{OcrConfig, convert_with_ocr};

    fn models_dir() -> std::path::PathBuf {
        std::env::var_os("DOC_CONVERT_OCR_MODELS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| {
                        std::path::PathBuf::from(home)
                            .join(".cache/linchpin-apps/ocr-models/monkt-ppocr-en")
                    })
                    .unwrap_or_default()
            })
    }

    /// The provisioned model set, or `None` (with a printed reason) when
    /// any of the three files is missing.
    fn models() -> Option<OcrConfig> {
        let dir = models_dir();
        let det = dir.join("ch_PP-OCRv3_det.onnx");
        let rec = dir.join("en_PP-OCRv5_mobile_rec.onnx");
        let dict = dir.join("en_PP-OCRv5_dict.txt");
        for path in [&det, &rec, &dict] {
            if !path.exists() {
                eprintln!("skipping OCR test: model not found at {}", path.display());
                return None;
            }
        }
        Some(OcrConfig {
            det_model: Some(det),
            rec_model: Some(rec),
            dict: Some(dict),
        })
    }

    /// A generated OCR fixture, or `None` (with a printed reason) when
    /// `tests/fixtures/out` has not been produced.
    fn ocr_fixture(name: &str) -> Option<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/out")
            .join(name);
        match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                eprintln!(
                    "skipping OCR test: fixture {} unreadable ({e}); \
                     regenerate with tests/fixtures/make_ocr_fixtures.py",
                    path.display()
                );
                None
            }
        }
    }

    /// Assert every region bbox lies inside the media box (small tolerance).
    fn assert_regions_in_page(out: &doc_convert::Conversion, page_w: f32, page_h: f32) {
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
    fn bbox_of<'a>(out: &'a doc_convert::Conversion, needle: &str) -> &'a doc_convert::Bbox {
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
    fn scanned_pdf_is_ocrd() {
        let Some(cfg) = models() else { return };
        let Some(bytes) = ocr_fixture("scan.pdf") else {
            return;
        };
        let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("scan.pdf OCR");
        assert_eq!(out.kind, Kind::Pdf);
        assert_eq!(out.pages[0].provenance, doc_convert::Provenance::Ocr);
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
    fn two_tile_page_recognises_both_tiles() {
        let Some(cfg) = models() else { return };
        let Some(bytes) = ocr_fixture("tiled.pdf") else {
            return;
        };
        let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("tiled.pdf OCR");
        assert_eq!(out.pages[0].provenance, doc_convert::Provenance::Ocr);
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
    fn a_typed_stamp_does_not_hide_the_scan() {
        let Some(cfg) = models() else { return };
        let (Some(plain), Some(stamped)) = (ocr_fixture("scan.pdf"), ocr_fixture("stamped.pdf"))
        else {
            return;
        };
        let plain = convert_with_ocr(&plain, None, &defaults(), &cfg).expect("scan.pdf OCR");
        let out = convert_with_ocr(&stamped, None, &defaults(), &cfg).expect("stamped.pdf OCR");
        let page = &out.pages[0];
        assert_eq!(page.provenance, doc_convert::Provenance::Ocr);
        assert!(out.markdown.contains("Consideration"), "{}", out.markdown);
        // The stamp is at the foot, so it comes after the text of the scan.
        assert!(
            out.markdown.trim_end().ends_with("ABC000123"),
            "{}",
            out.markdown
        );
        assert_eq!(page.regions.len(), plain.pages[0].regions.len() + 1);
        let stamp = page.regions.last().expect("stamp region");
        assert_eq!(stamp.provenance, doc_convert::Provenance::NativeText);
        assert!(out.dropped.is_empty(), "{:?}", out.dropped);
    }

    /// The text of a picture is read, and stays apart from the typed text.
    fn assert_receipt_is_apart(out: &doc_convert::Conversion) {
        let [typed, picture] = out.pages[0].blocks.as_slice() else {
            panic!("expected two blocks, got {:?}", out.pages[0].blocks);
        };
        assert_eq!(typed.provenance, doc_convert::Provenance::NativeText);
        assert!(typed.markdown.contains("The Tenant paid"), "{typed:?}");
        assert!(!typed.markdown.contains("RECEIPT"), "{typed:?}");
        assert_eq!(picture.provenance, doc_convert::Provenance::Ocr);
        assert!(picture.markdown.contains("RECEIPT"), "{picture:?}");
        assert_eq!(out.pages[0].provenance, doc_convert::Provenance::Ocr);
        assert!(out.dropped.is_empty(), "{:?}", out.dropped);
    }

    #[test]
    fn a_picture_on_a_typed_page_is_read() {
        let Some(cfg) = models() else { return };
        for name in ["receipt.pdf", "receipt.docx"] {
            let Some(bytes) = ocr_fixture(name) else {
                return;
            };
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
        assert_eq!(out.pages[1].provenance, doc_convert::Provenance::Fallback);
    }

    #[test]
    fn png_input_is_ocrd() {
        let Some(cfg) = models() else { return };
        let Some(bytes) = ocr_fixture("invoice.png") else {
            return;
        };
        let out = convert_with_ocr(&bytes, None, &defaults(), &cfg).expect("invoice.png OCR");
        assert_eq!(out.kind, Kind::Png);
        assert_eq!(out.pages[0].provenance, doc_convert::Provenance::Ocr);
        assert!(!out.markdown.trim().is_empty());
    }

    #[test]
    fn text_layer_pdf_is_never_ocrd() {
        // A bogus model set: if the text page were routed to OCR, loading
        // the models would fail. Success with NativeText proves it was not.
        let bogus = |name: &str| Some(std::path::PathBuf::from(format!("/nonexistent/{name}")));
        let cfg = OcrConfig {
            det_model: bogus("det.onnx"),
            rec_model: bogus("rec.onnx"),
            dict: bogus("dict.txt"),
        };
        let out =
            convert_with_ocr(&fixture("text.pdf"), None, &defaults(), &cfg).expect("text.pdf");
        assert!(
            out.pages
                .iter()
                .all(|p| p.provenance == doc_convert::Provenance::NativeText),
            "a text-layer page must stay native"
        );
    }

    #[test]
    fn tiny_image_is_skipped_not_ocrd() {
        let Some(cfg) = models() else { return };
        let Some(bytes) = ocr_fixture("tiny.pdf") else {
            return;
        };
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
        // Needs only the fixture, never the models: the default config sets
        // no paths, so a scanned page must fail with Unsupported.
        let Some(bytes) = ocr_fixture("scan.pdf") else {
            return;
        };
        let err = convert_with_ocr(&bytes, None, &defaults(), &OcrConfig::default())
            .expect_err("no models");
        assert!(matches!(err, ConvertError::Unsupported { .. }), "got {err}");
    }
}
