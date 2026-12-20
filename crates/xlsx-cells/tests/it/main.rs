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
