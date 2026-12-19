//! Integration tests for doc-convert L1 (native PDF + DOCX).
//! Fixtures are synthetic; see tests/fixtures/make_fixtures.py.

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

#[test]
fn hint_mismatch_is_malformed() {
    let err = convert(&fixture("text.pdf"), Some(Kind::Docx), &defaults()).expect_err("hint");
    assert!(matches!(err, ConvertError::Malformed(_)), "got {err}");
}
