#![forbid(unsafe_code)]
//! XLSX-only, bounded cell reader built on public `office_oxide` 0.1.17 rustdoc.
//!
//! Facts only: source sheet order/name, absolute 0-based coordinates, typed
//! values, and formula vs. cached-value distinction. Date-styled numeric
//! cells are returned as parsed floating-point serials with the workbook
//! `date1904` flag; no calendar date is invented. Recognized ISO date cells
//! are rejected because the underlying parser can discard their time zone.
//! This reader covers cells only, not a complete workbook extraction.

use std::collections::HashSet;
use std::io::Cursor;

use office_oxide::limits::Limits;
use office_oxide::options::{OnIncomplete, ParseOptions};
use office_oxide::xlsx::cell::CellValue;
use office_oxide::xlsx::workbook::SheetState as EngineSheetState;
use office_oxide::{Document, DocumentFormat};

mod source_types;

/// Maximum caller-supplied input, checked before any parsing.
pub const MAX_INPUT_BYTES: usize = 8 << 20;
const MAX_SHEETS: usize = 128;
/// Maximum number of output cells across the workbook.
pub const MAX_CELLS: usize = 100_000;
const MAX_OUTPUT_TEXT_BYTES: usize = 16 << 20;

/// Per-document limits based on `Limits::strict()`. Carried through
/// `ParseOptions` only; no process-wide limit is changed.
pub fn xlsx_limits() -> Limits {
    let mut limits = Limits::strict();
    limits.package_entries = 1_000;
    limits.package_bytes = 32 << 20;
    limits.part_bytes = 8 << 20;
    limits.inflate_ratio = 100;
    limits.embedded_depth = 1;
    limits.embedded_packages = 4;
    limits.text_chars = 1_048_576;
    limits.memory_bytes = 64 << 20;
    limits
}

fn parse_options() -> ParseOptions {
    let mut options = ParseOptions::strict();
    options.limits = xlsx_limits();
    options.on_incomplete = OnIncomplete::Error;
    options
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    TooLarge { len: usize, max: usize },
    TooManyCells { max: usize },
    TooMuchText { max: usize },
    Empty,
    Engine(String),
    Unsupported { reason: String },
    Damaged { reason: String },
    Incomplete { reason: String },
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { len, max } => write!(f, "input {len} bytes exceeds limit {max}"),
            Self::TooManyCells { max } => write!(f, "workbook exceeds {max} cells"),
            Self::TooMuchText { max } => write!(f, "workbook output exceeds {max} text bytes"),
            Self::Empty => write!(f, "empty input"),
            Self::Engine(e) => write!(f, "engine error: {e}"),
            Self::Unsupported { reason } => write!(f, "unsupported: {reason}"),
            Self::Damaged { reason } => write!(f, "damaged: {reason}"),
            Self::Incomplete { reason } => write!(f, "incomplete: {reason}"),
        }
    }
}
impl std::error::Error for ReadError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetState {
    Visible,
    Hidden,
    VeryHidden,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypedValue {
    Empty,
    Number(f64),
    /// Numeric cell whose style the underlying reader recognizes as date-like.
    /// This is the parsed `f64`, not the source's original decimal spelling.
    /// It may encode a date, time or duration. Date interpretation also
    /// requires the workbook `date1904` flag and appropriate domain context.
    DateStyledSerial(f64),
    Text(String),
    Boolean(bool),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub col: u32,
    pub row: u32,
    /// Cached value when `formula` is present; otherwise the literal value.
    pub value: TypedValue,
    /// Formula text as stored, without a leading `=`, when present.
    pub formula: Option<String>,
    /// Source style index; only date-like classification is interpreted.
    pub style_index: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub index: usize,
    pub name: String,
    pub state: SheetState,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Workbook {
    pub date1904: bool,
    pub sheets: Vec<Sheet>,
    /// This reader does not inspect all non-cell content or preserve formatting.
    pub unassessed_content: bool,
}

/// Read all cells from caller-supplied XLSX bytes. XLSX only: any other
/// format, macro workbook, detected unreadable sheet/part, or formula without a
/// cached value is rejected rather than silently dropped. The underlying reader
/// cannot validate all source cell types; see the crate README.
pub fn read_cells(input: &[u8]) -> Result<Workbook, ReadError> {
    if input.is_empty() {
        return Err(ReadError::Empty);
    }
    if input.len() > MAX_INPUT_BYTES {
        return Err(ReadError::TooLarge {
            len: input.len(),
            max: MAX_INPUT_BYTES,
        });
    }
    let doc = Document::from_reader_with(
        Cursor::new(input.to_vec()),
        DocumentFormat::Xlsx,
        &parse_options(),
    )
    .map_err(|e| ReadError::Engine(e.to_string()))?;
    if doc.format() != DocumentFormat::Xlsx {
        return Err(ReadError::Unsupported {
            reason: "not XLSX".into(),
        });
    }
    let Some(xlsx) = doc.as_xlsx() else {
        return Err(ReadError::Unsupported {
            reason: "document did not parse as XLSX".into(),
        });
    };
    if xlsx.has_macros {
        return Err(ReadError::Unsupported {
            reason: "workbook contains macros (vbaProject)".into(),
        });
    }
    if !xlsx.unreadable_sheets.is_empty() || xlsx.unreadable_sheets_omitted > 0 {
        return Err(ReadError::Damaged {
            reason: "unreadable sheet(s) present".into(),
        });
    }
    if !xlsx.unreadable_parts.is_empty() || xlsx.unreadable_parts_omitted > 0 {
        return Err(ReadError::Damaged {
            reason: "unreadable part(s) present".into(),
        });
    }
    if xlsx.worksheets.is_empty() {
        return Err(ReadError::Unsupported {
            reason: "workbook has no worksheets".into(),
        });
    }
    if xlsx.worksheets.len() > MAX_SHEETS || xlsx.workbook.sheets.len() != xlsx.worksheets.len() {
        return Err(ReadError::Unsupported {
            reason: "too many sheets or workbook contains unrepresented sheets".into(),
        });
    }
    // Validate source cell types in the actual resolved worksheet parts;
    // the engine alone can coerce some invalid source types.
    source_types::validate_source_types(input, &xlsx.workbook, xlsx.shared_strings.strings.len())?;

    let mut sheets = Vec::with_capacity(xlsx.worksheets.len());
    let mut total_cells = 0usize;
    let mut output_text_bytes = 0usize;
    let date_styles = xlsx.date_style_indices();
    for (index, ws) in xlsx.worksheets.iter().enumerate() {
        output_text_bytes = output_text_bytes.saturating_add(ws.name.len());
        if output_text_bytes > MAX_OUTPUT_TEXT_BYTES {
            return Err(ReadError::TooMuchText {
                max: MAX_OUTPUT_TEXT_BYTES,
            });
        }
        if xlsx.workbook.sheets[index].name != ws.name
            || ws.kind != office_oxide::ir::SheetKind::Worksheet
        {
            return Err(ReadError::Unsupported {
                reason: "unsupported or mismatched sheet".into(),
            });
        }
        if let Some(damage) = &ws.damage {
            return Err(ReadError::Damaged {
                reason: format!("sheet {:?}: {damage}", ws.name),
            });
        }
        if ws.formulas_dropped > 0 {
            return Err(ReadError::Incomplete {
                reason: format!(
                    "sheet {:?}: {} formula(s) dropped by engine",
                    ws.name, ws.formulas_dropped
                ),
            });
        }
        if ws.comments_truncated {
            return Err(ReadError::Incomplete {
                reason: format!("sheet {:?}: comments truncated", ws.name),
            });
        }
        let state = match ws.state {
            EngineSheetState::Visible => SheetState::Visible,
            EngineSheetState::Hidden => SheetState::Hidden,
            EngineSheetState::VeryHidden => SheetState::VeryHidden,
        };
        let mut seen = HashSet::new();
        let mut cells = Vec::new();
        for row in &ws.rows {
            for cell in &row.cells {
                total_cells += 1;
                if total_cells > MAX_CELLS {
                    return Err(ReadError::TooManyCells { max: MAX_CELLS });
                }
                if cell.reference.col > office_oxide::xlsx::cell::MAX_COL
                    || cell.reference.row >= office_oxide::xlsx::cell::MAX_ROWS
                    || cell.reference.row.checked_add(1) != Some(row.index)
                {
                    return Err(ReadError::Damaged {
                        reason: "cell coordinate outside its row or grid".into(),
                    });
                }
                if cell.vm().is_some() || cell.rich_runs().is_some() {
                    return Err(ReadError::Unsupported {
                        reason: "rich cell content is not preserved".into(),
                    });
                }
                let date_styled = matches!(&cell.value, CellValue::Number(_))
                    && cell
                        .style_index
                        .is_some_and(|style| date_styles.contains(&style));
                if !seen.insert((cell.reference.col, cell.reference.row)) {
                    return Err(ReadError::Damaged {
                        reason: format!("sheet {:?}: duplicate cell {}", ws.name, cell.reference),
                    });
                }
                let formula = cell.formula().map(str::to_owned);
                let value = match typed_value(&xlsx.shared_strings, &cell.value)? {
                    TypedValue::Number(n) if date_styled => TypedValue::DateStyledSerial(n),
                    value => value,
                };
                let text_bytes = match &value {
                    TypedValue::Text(s) | TypedValue::Error(s) => s.len(),
                    _ => 0,
                } + formula.as_ref().map_or(0, String::len);
                output_text_bytes = output_text_bytes.saturating_add(text_bytes);
                if output_text_bytes > MAX_OUTPUT_TEXT_BYTES {
                    return Err(ReadError::TooMuchText {
                        max: MAX_OUTPUT_TEXT_BYTES,
                    });
                }
                if formula.is_some() && matches!(value, TypedValue::Empty) {
                    return Err(ReadError::Incomplete {
                        reason: format!(
                            "sheet {:?} cell {}: formula without cached value",
                            ws.name, cell.reference
                        ),
                    });
                }
                cells.push(Cell {
                    col: cell.reference.col,
                    row: cell.reference.row,
                    value,
                    formula,
                    style_index: cell.style_index,
                });
            }
        }
        cells.sort_by_key(|c| (c.row, c.col));
        sheets.push(Sheet {
            index,
            name: ws.name.clone(),
            state,
            cells,
        });
    }
    Ok(Workbook {
        date1904: xlsx.workbook.date1904,
        sheets,
        unassessed_content: true,
    })
}

fn typed_value(
    shared: &office_oxide::xlsx::shared_strings::SharedStringTable,
    value: &CellValue,
) -> Result<TypedValue, ReadError> {
    Ok(match value {
        CellValue::Empty => TypedValue::Empty,
        CellValue::Number(n) => {
            if !n.is_finite() {
                return Err(ReadError::Damaged {
                    reason: "non-finite number".into(),
                });
            }
            TypedValue::Number(*n)
        }
        CellValue::String(s) => TypedValue::Text(s.clone()),
        CellValue::SharedString(i) => match shared.get_shared(*i) {
            Some(s) if s.rich_text.is_some() => {
                return Err(ReadError::Unsupported {
                    reason: "rich cell content is not preserved".into(),
                });
            }
            Some(s) => TypedValue::Text(s.text.clone()),
            None => {
                return Err(ReadError::Damaged {
                    reason: format!("shared string index {i} missing"),
                });
            }
        },
        CellValue::Boolean(b) => TypedValue::Boolean(*b),
        CellValue::Error(e) => TypedValue::Error(e.clone()),
        CellValue::Date(_) => {
            return Err(ReadError::Unsupported {
                reason: "date cells may have lost source time-zone information".into(),
            });
        }
    })
}
