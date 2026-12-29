//! Integration tests for doc-convert L1 (native PDF + DOCX).
//! Fixtures are synthetic; see tests/fixtures/make_fixtures.py.

#[cfg(feature = "ocr")]
mod ocr;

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
