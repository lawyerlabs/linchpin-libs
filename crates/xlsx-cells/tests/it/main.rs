use std::io::Cursor;

use office_oxide::xlsx::write::{CellData, CellStyle, NumberFormat, XlsxWriter};
use xlsx_cells::{ReadError, SheetState, TypedValue, read_cells};

// Synthetic fixtures only, generated with the public office_oxide writer API.
fn build(rows: Vec<Vec<CellData>>) -> Vec<u8> {
    let mut w = XlsxWriter::new();
    {
        let mut sheet = w.add_sheet("Data");
        for r in rows {
            sheet.add_row(r);
        }
    }
    let mut out = Cursor::new(Vec::new());
    w.write_to(&mut out).expect("writer");
    out.into_inner()
}

#[test]
fn typed_values_absolute_coordinates_and_formula_cached_distinction() {
    let bytes = build(vec![
        vec![
            CellData::String("Name".into()),
            CellData::Number(42.0),
            CellData::Boolean(true),
        ],
        vec![CellData::FormulaWithValue {
            formula: "SUM(B1:B1)".into(),
            cached: Box::new(CellData::Number(42.0)),
        }],
    ]);
    let wb = read_cells(&bytes).expect("read");
    assert_eq!(wb.sheets.len(), 1);
    assert!(wb.unassessed_content);
    let sheet = &wb.sheets[0];
    assert_eq!(
        (sheet.index, sheet.name.as_str(), sheet.state),
        (0, "Data", SheetState::Visible)
    );
    assert_eq!(sheet.cells.len(), 4);
    assert_eq!((sheet.cells[0].col, sheet.cells[0].row), (0, 0));
    assert_eq!(sheet.cells[0].value, TypedValue::Text("Name".into()));
    assert_eq!((sheet.cells[1].col, sheet.cells[1].row), (1, 0));
    assert_eq!(sheet.cells[1].value, TypedValue::Number(42.0));
    assert_eq!(sheet.cells[2].value, TypedValue::Boolean(true));
    let formula = &sheet.cells[3];
    assert_eq!((formula.col, formula.row), (0, 1));
    assert_eq!(formula.formula.as_deref(), Some("SUM(B1:B1)"));
    assert_eq!(formula.value, TypedValue::Number(42.0)); // cached, visibly distinct
    assert_eq!((sheet.index, sheet.name.as_str()), (0, "Data"));
}

#[test]
fn formula_without_cached_value_is_incomplete() {
    let bytes = build(vec![vec![CellData::Formula("1+1".into())]]);
    assert!(matches!(
        read_cells(&bytes),
        Err(ReadError::Incomplete { .. })
    ));
}

#[test]
fn sparse_cell_keeps_its_absolute_coordinate() {
    let mut writer = XlsxWriter::new();
    writer
        .add_sheet("Data")
        .set_cell(20, 4, CellData::String("synthetic".into()));
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let workbook = read_cells(&out.into_inner()).unwrap();
    assert_eq!(
        (
            workbook.sheets[0].cells[0].row,
            workbook.sheets[0].cells[0].col
        ),
        (20, 4)
    );
}

#[test]
fn date_styled_number_preserves_original_serial() {
    let mut writer = XlsxWriter::new();
    writer.add_sheet("Data").set_cell_styled(
        0,
        0,
        CellData::Number(45_000.0),
        CellStyle::new().number_format(NumberFormat::Date),
    );
    writer.add_sheet("Ambiguous").set_cell_styled(
        0,
        0,
        CellData::Number(60.0),
        CellStyle::new().number_format(NumberFormat::Date),
    );
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let wb = read_cells(&out.into_inner()).expect("date-styled serial");
    assert!(!wb.date1904);
    assert_eq!(
        wb.sheets[0].cells[0].value,
        TypedValue::DateStyledSerial(45_000.0)
    );
    assert_eq!(
        wb.sheets[1].cells[0].value,
        TypedValue::DateStyledSerial(60.0)
    );
}

#[test]
fn custom_date_format_preserves_fractional_serial() {
    let mut writer = XlsxWriter::new();
    writer.add_sheet("Data").set_cell_styled(
        0,
        0,
        CellData::Number(45_000.5),
        CellStyle::new().number_format_code("yyyy-mm-dd hh:mm:ss"),
    );
    writer.add_sheet("Time").set_cell_styled(
        0,
        0,
        CellData::Number(0.5),
        CellStyle::new().number_format_code("hh:mm:ss"),
    );
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let wb = read_cells(&out.into_inner()).expect("fractional serial");
    assert_eq!(
        wb.sheets[0].cells[0].value,
        TypedValue::DateStyledSerial(45_000.5)
    );
    assert_eq!(
        wb.sheets[1].cells[0].value,
        TypedValue::DateStyledSerial(0.5)
    );
}

#[test]
fn date1904_ambiguous_serial_is_returned_with_flag_not_a_date() {
    let wb = read_cells(include_bytes!("../fixtures/date1904-serial.xlsx")).expect("1904 serial");
    assert!(wb.date1904);
    assert_eq!(
        wb.sheets[0].cells[0].value,
        TypedValue::DateStyledSerial(61.5)
    );
}

#[test]
fn date_styled_formula_cached_value_keeps_formula_distinction() {
    let mut writer = XlsxWriter::new();
    writer.add_sheet("Data").set_cell_styled(
        0,
        0,
        CellData::FormulaWithValue {
            formula: "TODAY()+0.5".into(),
            cached: Box::new(CellData::Number(45_000.5)),
        },
        CellStyle::new().number_format(NumberFormat::Date),
    );
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let wb = read_cells(&out.into_inner()).expect("formula cached serial");
    assert_eq!(
        wb.sheets[0].cells[0].formula.as_deref(),
        Some("TODAY()+0.5")
    );
    assert_eq!(
        wb.sheets[0].cells[0].value,
        TypedValue::DateStyledSerial(45_000.5)
    );
}

#[test]
fn explicit_offset_date_is_rejected() {
    let bytes = include_bytes!("../fixtures/offset-date.xlsx");
    assert!(matches!(
        read_cells(bytes),
        Err(ReadError::Unsupported { .. })
    ));
}

#[test]
fn shared_formula_followers_are_not_presented_as_literals() {
    match read_cells(include_bytes!("../fixtures/shared-formula.xlsx")) {
        Ok(workbook) => {
            let cells = &workbook.sheets[0].cells;
            assert_eq!(cells.len(), 2);
            assert!(cells.iter().all(|cell| cell.formula.is_some()));
        }
        Err(
            ReadError::Incomplete { .. } | ReadError::Unsupported { .. } | ReadError::Engine(_),
        ) => {}
        other => panic!("unexpected shared-formula result: {other:?}"),
    }
}

#[test]
fn duplicate_or_misplaced_cell_is_not_silently_accepted() {
    assert!(read_cells(include_bytes!("../fixtures/duplicate-cell.xlsx")).is_err());
    assert!(read_cells(include_bytes!("../fixtures/wrong-row.xlsx")).is_err());
}

#[test]
fn rejects_oversize_empty_and_garbage() {
    assert!(matches!(
        read_cells(&vec![0u8; xlsx_cells::MAX_INPUT_BYTES + 1]),
        Err(ReadError::TooLarge { .. })
    ));
    assert!(matches!(read_cells(&[]), Err(ReadError::Empty)));
    assert!(matches!(
        read_cells(b"not a zip"),
        Err(ReadError::Engine(_))
    ));
    let mut truncated = build(vec![vec![CellData::Number(1.0)]]);
    truncated.truncate(truncated.len() / 2);
    assert!(matches!(
        read_cells(&truncated),
        Err(ReadError::Engine(_) | ReadError::Damaged { .. } | ReadError::Incomplete { .. })
    ));
}

#[test]
fn compressed_oversize_sheet_is_rejected() {
    let mut writer = XlsxWriter::new();
    let mut sheet = writer.add_sheet("Data");
    let text = "x".repeat(10_000);
    for _ in 0..900 {
        sheet.add_row(vec![CellData::String(text.clone())]);
    }
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let bytes = out.into_inner();
    assert!(
        bytes.len() < xlsx_cells::MAX_INPUT_BYTES,
        "fixture must exercise decompression rather than input size"
    );
    assert!(read_cells(&bytes).is_err());
}

#[test]
fn workbook_with_too_many_cells_is_rejected() {
    let mut writer = XlsxWriter::new();
    let mut sheet = writer.add_sheet("Data");
    for _ in 0..=xlsx_cells::MAX_CELLS {
        sheet.add_row(vec![CellData::Number(1.0)]);
    }
    let mut out = Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    assert!(matches!(
        read_cells(&out.into_inner()),
        Err(ReadError::TooManyCells { .. })
    ));
}

#[test]
fn limits_are_strict_and_bounded() {
    let l = xlsx_cells::xlsx_limits();
    assert!(l.package_bytes <= (32 << 20));
    assert!(l.part_bytes <= (8 << 20));
    assert_eq!(l.inflate_ratio, 100);
    assert_eq!(l.embedded_depth, 1);
}

// --- Source-type validation: hand-built synthetic zips (full XML control) ---
use std::io::Write as _;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn zip_parts(parts: &[(&str, String)]) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        w.start_file(
            *name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
        w.write_all(content.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const RT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn workbook_xml(sheets: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="{MAIN}" xmlns:r="{RT}"><sheets>{sheets}</sheets></workbook>"#
    )
}
fn rels_xml(rels: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}">{rels}</Relationships>"#
    )
}
fn sheet_xml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{MAIN}"><sheetData>{body}</sheetData></worksheet>"#
    )
}
fn one_sheet_xlsx(sheet: String, rel_target: &str) -> Vec<u8> {
    zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="{rel_target}"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}
fn valid_sheet() -> String {
    sheet_xml(
        r#"<row r="1"><c r="A1" t="b"><v>1</v></c><c r="B1"><v>42.5</v></c><c r="C1" t="inlineStr"><is><t>hi</t></is></c><c r="D1"><f>1+1</f><v>2</v></c></row>"#,
    )
}

#[test]
fn source_validation_accepts_valid_and_nonconventional_target() {
    let wb = read_cells(&one_sheet_xlsx(valid_sheet(), "worksheets/sheet1.xml")).expect("valid");
    assert_eq!(wb.sheets[0].cells.len(), 4);
    // Non-conventional name: resolution must follow the relationship, not sheet1.xml.
    let bytes = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="../xl/data/primary.xml"/>"#
            )),
        ),
        ("xl/data/primary.xml", valid_sheet()),
    ]);
    assert!(read_cells(&bytes).is_ok());
}

#[test]
fn source_validation_rejects_invalid_bool_date_numeric_unknown_type() {
    for (body, label) in [
        (r#"<row r="1"><c r="A1" t="b"><v>2</v></c></row>"#, "bool 2"),
        (
            r#"<row r="1"><c r="A1" t="d"><v>2020-01-01T00:00:00Z</v></c></row>"#,
            "date",
        ),
        (r#"<row r="1"><c r="A1"><v>NaN</v></c></row>"#, "NaN"),
        (r#"<row r="1"><c r="A1"><v>inf</v></c></row>"#, "inf"),
        (
            r#"<row r="1"><c r="A1" t="q"><v>1</v></c></row>"#,
            "unknown t",
        ),
        (
            r#"<row r="1"><c r="A1" t="s"><v>9</v></c></row>"#,
            "shared without part",
        ),
    ] {
        let res = read_cells(&one_sheet_xlsx(sheet_xml(body), "worksheets/sheet1.xml"));
        assert!(res.is_err(), "{label} must be rejected");
    }
}

#[test]
fn source_validation_rejects_shared_index_out_of_range() {
    let bytes = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{RT}/sharedStrings" Target="sharedStrings.xml"/>"#
            )),
        ),
        (
            "xl/worksheets/sheet1.xml",
            sheet_xml(r#"<row r="1"><c r="A1" t="s"><v>1</v></c></row>"#),
        ),
        (
            "xl/sharedStrings.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="{MAIN}"><si><t>only</t></si></sst>"#
            ),
        ),
    ]);
    assert!(read_cells(&bytes).is_err());
}

#[test]
fn source_validation_rejects_duplicate_missing_and_external_relationships() {
    // duplicate Id
    let dup = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", valid_sheet()),
    ]);
    assert!(read_cells(&dup).is_err());
    // missing relationship for sheet
    let missing = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId9"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", valid_sheet()),
    ]);
    assert!(read_cells(&missing).is_err());
    // external target
    let ext = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="https://example.invalid/sheet.xml" TargetMode="External"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", valid_sheet()),
    ]);
    assert!(read_cells(&ext).is_err());
}

#[test]
fn source_validation_rejects_unclosed_and_wrong_namespace() {
    let unclosed = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row>"#
    );
    assert!(read_cells(&one_sheet_xlsx(unclosed, "worksheets/sheet1.xml")).is_err());
    let wrong_ns =
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://example.invalid/not-main"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#
            .to_string();
    assert!(read_cells(&one_sheet_xlsx(wrong_ns, "worksheets/sheet1.xml")).is_err());
}

#[test]
fn source_validation_checks_second_sheet() {
    let bytes = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="xl/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(
                r#"<sheet name="One" sheetId="1" r:id="rId1"/><sheet name="Two" sheetId="2" r:id="rId2"/>"#,
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{RT}/worksheet" Target="worksheets/sheet2.xml"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", valid_sheet()),
        (
            "xl/worksheets/sheet2.xml",
            sheet_xml(r#"<row r="1"><c r="A1" t="b"><v>yes</v></c></row>"#),
        ),
    ]);
    assert!(read_cells(&bytes).is_err());
}

#[test]
fn rejects_different_engine_and_validation_workbooks() {
    let bytes = zip_parts(&[
        (
            "_rels/.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/officeDocument" Target="other/workbook.xml"/>"#
            )),
        ),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        (
            "xl/worksheets/sheet1.xml",
            sheet_xml(r#"<row r="1"><c r="A1" t="b"><v>2</v></c></row>"#),
        ),
        (
            "other/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        ("other/worksheets/sheet1.xml", valid_sheet()),
    ]);
    assert!(
        read_cells(&bytes).is_err(),
        "scanner must not validate a different sheet than the engine reads"
    );
}

#[test]
fn rejects_shared_strings_table_differing_from_engine_fixed_part() {
    // Engine reads fixed xl/sharedStrings.xml (1 entry); a rel points at a
    // different table (2 entries). Index 1 is valid only against the rel table.
    let bytes = zip_parts(&[
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{RT}/sharedStrings" Target="../other/sharedStrings.xml"/>"#
            )),
        ),
        (
            "xl/worksheets/sheet1.xml",
            sheet_xml(r#"<row r="1"><c r="A1" t="s"><v>1</v></c></row>"#),
        ),
        (
            "xl/sharedStrings.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="{MAIN}"><si><t>only</t></si></sst>"#
            ),
        ),
        (
            "other/sharedStrings.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="{MAIN}"><si><t>a</t></si><si><t>b</t></si></sst>"#
            ),
        ),
    ]);
    assert!(read_cells(&bytes).is_err());
}

#[test]
fn rejects_percent_escaped_and_fallback_worksheet_targets() {
    let pct = one_sheet_xlsx(valid_sheet(), "worksheets/sheet%31.xml");
    assert!(read_cells(&pct).is_err());
    // Resolved part missing: engine would fall back to xl/worksheets/sheet1.xml.
    let missing = one_sheet_xlsx(valid_sheet(), "worksheets/missing.xml");
    assert!(read_cells(&missing).is_err());
}

#[test]
fn rejects_prefixed_type_attr_invalid_values_and_misplaced_cell() {
    let prefixed = one_sheet_xlsx(
        sheet_xml(
            r#"<row r="1"><c r="A1" x:t="b" xmlns:x="http://example.invalid/x"><v>2</v></c></row>"#,
        ),
        "worksheets/sheet1.xml",
    );
    assert!(read_cells(&prefixed).is_err());
    let cdata = one_sheet_xlsx(
        sheet_xml(r#"<row r="1"><c r="A1"><v><![CDATA[1]]>bad</v></c></row>"#),
        "worksheets/sheet1.xml",
    );
    assert!(read_cells(&cdata).is_err());
    let general_ref = one_sheet_xlsx(
        sheet_xml(r#"<row r="1"><c r="A1"><v>&#49;bad</v></c></row>"#),
        "worksheets/sheet1.xml",
    );
    assert!(read_cells(&general_ref).is_err());
    let misplaced = one_sheet_xlsx(
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{MAIN}"><c r="A1"><v>1</v></c></worksheet>"#
        ),
        "worksheets/sheet1.xml",
    );
    assert!(read_cells(&misplaced).is_err());
}

#[test]
fn rejects_shared_index_with_sign() {
    let bytes = zip_parts(&[
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        (
            "xl/worksheets/sheet1.xml",
            sheet_xml(r#"<row r="1"><c r="A1" t="s"><v>+0</v></c></row>"#),
        ),
        (
            "xl/sharedStrings.xml",
            format!(r#"<sst xmlns="{MAIN}"><si><t>text</t></si></sst>"#),
        ),
    ]);
    assert!(read_cells(&bytes).is_err());
}

#[test]
fn cell_text_containing_encoding_is_not_an_xml_declaration() {
    let sheet = sheet_xml(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>encoding="example"</t></is></c></row>"#,
    )
    .replace(r#"<?xml version="1.0" encoding="UTF-8"?>"#, "");
    let bytes = one_sheet_xlsx(sheet, "worksheets/sheet1.xml");
    let workbook = read_cells(&bytes).expect("ordinary text is accepted");
    assert_eq!(
        workbook.sheets[0].cells[0].value,
        TypedValue::Text("encoding=\"example\"".into())
    );
}

#[test]
fn accepts_boolean_xml_lexical_forms() {
    let sheet = sheet_xml(
        r#"<row r="1"><c r="A1" t="b"><v>true</v></c><c r="B1" t="b"><v>false</v></c></row>"#,
    );
    let workbook =
        read_cells(&one_sheet_xlsx(sheet, "worksheets/sheet1.xml")).expect("valid boolean values");
    assert_eq!(workbook.sheets[0].cells[0].value, TypedValue::Boolean(true));
    assert_eq!(
        workbook.sheets[0].cells[1].value,
        TypedValue::Boolean(false)
    );
}

#[test]
fn accepts_workbook_with_directory_entries() {
    let bytes = zip_parts(&[
        ("xl/", String::new()),
        ("xl/worksheets/", String::new()),
        (
            "xl/workbook.xml",
            workbook_xml(r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels_xml(&format!(
                r#"<Relationship Id="rId1" Type="{RT}/worksheet" Target="worksheets/sheet1.xml"/>"#
            )),
        ),
        ("xl/worksheets/sheet1.xml", valid_sheet()),
    ]);
    assert!(read_cells(&bytes).is_ok());
}

#[test]
fn rejects_error_cell_without_a_value() {
    let sheet = sheet_xml(r#"<row r="1"><c r="A1" t="e"></c></row>"#);
    assert!(read_cells(&one_sheet_xlsx(sheet, "worksheets/sheet1.xml")).is_err());
}

#[test]
fn preserves_xml_encoded_cell_values() {
    let sheet = sheet_xml(
        r#"<row r="1"><c r="A1"><v><![CDATA[1]]></v></c><c r="B1"><v>&#49;</v></c><c r="C1" t="inlineStr"><is><t>A&amp;B</t></is></c></row>"#,
    );
    let workbook =
        read_cells(&one_sheet_xlsx(sheet, "worksheets/sheet1.xml")).expect("encoded values");
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells[0].value, TypedValue::Number(1.0));
    assert_eq!(cells[1].value, TypedValue::Number(1.0));
    assert_eq!(cells[2].value, TypedValue::Text("A&B".into()));
}
