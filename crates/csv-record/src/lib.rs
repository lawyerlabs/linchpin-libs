//! Bounded, strict CSV record parser.
//!
//! Provenance: behaviour is defined here from [RFC 4180](https://www.rfc-editor.org/rfc/rfc4180)
//! (comma delimiter,
//! double-quote quoting, `""` escape, CRLF record terminators) plus the
//! explicit extensions documented below. No third-party implementation was
//! consulted; tests use only synthetic strings generated in this crate.
//!
//! Supported dialect (anything else is an error, never guessed):
//! * Input is UTF-8 `&[u8]`. A leading UTF-8 BOM (`EF BB BF`) is an encoding
//!   marker: it is consumed before parsing, so the first record still starts
//!   on line 1 and the marker is not included in the first field. A BOM-only input behaves like empty
//!   input. A U+FEFF anywhere else is ordinary field data. Invalid UTF-8
//!   (including in a would-be BOM) is an error, and `max_input_bytes` is
//!   checked against the original input, BOM included.
//! * Tabs and non-ASCII text are accepted; other ASCII control bytes
//!   besides the documented line endings are rejected.
//! * Delimiter `,`, quote `"`, record terminators CRLF or LF (a lone CR
//!   outside quotes, and a lone CR inside quotes, is an error).
//! * A field is quoted only if `"` is its first byte. Inside quotes,
//!   `""` is one literal `"`, and embedded CRLF/LF are data and advance
//!   the physical line count. After a closing quote only `,`, a
//!   terminator, or end of input may follow.
//! * A final record without a terminator is returned. A trailing
//!   terminator does not create an extra record. An empty line is a
//!   record with one empty cell. Empty input yields no records.
//!
//! [`Record::byte_range`] is a half-open `Range<usize>` into the original
//! input (BOM included in the coordinate space): it starts at the record's
//! first byte and ends just past its terminator (LF or CRLF), or at the
//! original input length for a final unterminated record. The leading BOM
//! is excluded from the first record's range. Successive record ranges are
//! contiguous and ordered; a BOM-only input yields no records.
//! Slice the original input using these ranges. Parsing a later slice as a
//! separate file can treat a leading U+FEFF in that slice as a BOM.
//!
//! [`Record::start_line`] and [`Record::end_line`] are exact 1-based
//! physical lines: `start_line` is the line of the record's first byte;
//! `end_line` is the line containing the record's last byte (for a
//! terminated record, the line containing its terminator). A record spanning
//! embedded line breaks has `end_line > start_line`.

#![forbid(unsafe_code)]

/// Caller-supplied bounds. All limits are enforced before/while parsing;
/// exceeding one returns an error instead of truncating or skipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_records: usize,
    pub max_cells_per_record: usize,
    pub max_cell_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 16 * 1024 * 1024,
            max_records: 100_000,
            max_cells_per_record: 1_024,
            max_cell_bytes: 1024 * 1024,
        }
    }
}

/// One parsed record and its coordinates in the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub cells: Vec<String>,
    pub start_line: usize,
    pub end_line: usize,
    /// Half-open byte range into the original input, terminator included.
    /// Offsets are relative to the original input; a leading BOM is excluded
    /// from the first record. A final unterminated record ends at the
    /// original input length.
    pub byte_range: std::ops::Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    InvalidUtf8,
    /// Retained for compatibility with callers of the initial reader; a
    /// leading UTF-8 BOM is now accepted and does not produce this error.
    UnexpectedBom,
    InputTooLarge {
        limit: usize,
    },
    TooManyRecords {
        limit: usize,
    },
    TooManyCells {
        limit: usize,
    },
    CellTooLarge {
        limit: usize,
    },
    UnterminatedQuote {
        start_line: usize,
    },
    BareQuote {
        line: usize,
    },
    UnexpectedAfterQuote {
        line: usize,
    },
    LoneCr {
        line: usize,
    },
    ControlCharacter {
        line: usize,
    },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUtf8 => write!(f, "input is not valid UTF-8"),
            Self::UnexpectedBom => write!(f, "UTF-8 BOM is not supported"),
            Self::InputTooLarge { limit } => write!(f, "input exceeds {limit} bytes"),
            Self::TooManyRecords { limit } => write!(f, "more than {limit} records"),
            Self::TooManyCells { limit } => write!(f, "record has more than {limit} cells"),
            Self::CellTooLarge { limit } => write!(f, "cell exceeds {limit} bytes"),
            Self::UnterminatedQuote { start_line } => {
                write!(
                    f,
                    "quoted field starting on line {start_line} is not terminated"
                )
            }
            Self::BareQuote { line } => write!(f, "quote inside unquoted field on line {line}"),
            Self::UnexpectedAfterQuote { line } => {
                write!(f, "unexpected byte after closing quote on line {line}")
            }
            Self::LoneCr { line } => write!(f, "lone CR (not followed by LF) on line {line}"),
            Self::ControlCharacter { line } => {
                write!(f, "unsupported control character on line {line}")
            }
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    FieldStart,
    Unquoted,
    Quoted,
    QuoteInQuoted,
}

pub fn parse(input: &[u8], limits: &Limits) -> Result<Vec<Record>, ParseError> {
    if input.len() > limits.max_input_bytes {
        return Err(ParseError::InputTooLarge {
            limit: limits.max_input_bytes,
        });
    }
    let text = std::str::from_utf8(input).map_err(|_| ParseError::InvalidUtf8)?;
    // Consume a leading BOM as an encoding marker only; line numbers and
    // limits above already refer to the original input.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bytes = text.as_bytes();

    let mut records = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut line: usize = 1;
    let mut record_start: usize = 1;
    let mut quote_start: usize = 1;
    let mut state = State::FieldStart;
    let mut i = 0usize;
    // `at_record_start` distinguishes "no record pending" (EOF right after
    // a terminator) from a pending empty record.
    let mut pending = false;

    let push_cell =
        |cells: &mut Vec<String>, cell: &mut String, limits: &Limits| -> Result<(), ParseError> {
            if cells.len() >= limits.max_cells_per_record {
                return Err(ParseError::TooManyCells {
                    limit: limits.max_cells_per_record,
                });
            }
            cells.push(std::mem::take(cell));
            Ok(())
        };
    let bom_len = input.len() - bytes.len();
    let finish_record = |records: &mut Vec<Record>,
                         cells: &mut Vec<String>,
                         limits: &Limits,
                         start: usize,
                         end: usize,
                         byte_end: usize|
     -> Result<(), ParseError> {
        if records.len() >= limits.max_records {
            return Err(ParseError::TooManyRecords {
                limit: limits.max_records,
            });
        }
        // Start is the previous record's end (contiguity), or just past a
        // leading BOM for the first record.
        let byte_start = records.last().map(|r| r.byte_range.end).unwrap_or(bom_len);
        records.push(Record {
            cells: std::mem::take(cells),
            start_line: start,
            end_line: end,
            byte_range: byte_start..byte_end + bom_len,
        });
        Ok(())
    };
    macro_rules! check_cell_len {
        () => {
            if cell.len() > limits.max_cell_bytes {
                return Err(ParseError::CellTooLarge {
                    limit: limits.max_cell_bytes,
                });
            }
        };
    }

    while i < bytes.len() {
        let b = bytes[i];
        if (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7f {
            return Err(ParseError::ControlCharacter { line });
        }
        match state {
            State::FieldStart => {
                pending = true;
                match b {
                    b'"' => {
                        quote_start = line;
                        state = State::Quoted;
                        i += 1;
                    }
                    b',' => {
                        push_cell(&mut cells, &mut cell, limits)?;
                        i += 1;
                    }
                    b'\n' => {
                        push_cell(&mut cells, &mut cell, limits)?;
                        finish_record(&mut records, &mut cells, limits, record_start, line, i + 1)?;
                        line += 1;
                        record_start = line;
                        pending = false;
                        i += 1;
                    }
                    b'\r' => {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            push_cell(&mut cells, &mut cell, limits)?;
                            finish_record(
                                &mut records,
                                &mut cells,
                                limits,
                                record_start,
                                line,
                                i + 2,
                            )?;
                            line += 1;
                            record_start = line;
                            pending = false;
                            i += 2;
                        } else {
                            return Err(ParseError::LoneCr { line });
                        }
                    }
                    _ => {
                        state = State::Unquoted; /* fall through to append below */
                    }
                }
                if state == State::Unquoted {
                    let ch_len = utf8_len(b);
                    cell.push_str(&text[i..i + ch_len]);
                    check_cell_len!();
                    i += ch_len;
                }
            }
            State::Unquoted => match b {
                b',' => {
                    push_cell(&mut cells, &mut cell, limits)?;
                    state = State::FieldStart;
                    i += 1;
                }
                b'\n' => {
                    push_cell(&mut cells, &mut cell, limits)?;
                    finish_record(&mut records, &mut cells, limits, record_start, line, i + 1)?;
                    line += 1;
                    record_start = line;
                    pending = false;
                    state = State::FieldStart;
                    i += 1;
                }
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        push_cell(&mut cells, &mut cell, limits)?;
                        finish_record(&mut records, &mut cells, limits, record_start, line, i + 2)?;
                        line += 1;
                        record_start = line;
                        pending = false;
                        state = State::FieldStart;
                        i += 2;
                    } else {
                        return Err(ParseError::LoneCr { line });
                    }
                }
                b'"' => return Err(ParseError::BareQuote { line }),
                _ => {
                    let ch_len = utf8_len(b);
                    cell.push_str(&text[i..i + ch_len]);
                    check_cell_len!();
                    i += ch_len;
                }
            },
            State::Quoted => match b {
                b'"' => {
                    state = State::QuoteInQuoted;
                    i += 1;
                }
                b'\n' => {
                    cell.push('\n');
                    line += 1;
                    i += 1;
                    check_cell_len!();
                }
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        cell.push_str("\r\n");
                        line += 1;
                        i += 2;
                        check_cell_len!();
                    } else {
                        return Err(ParseError::LoneCr { line });
                    }
                }
                _ => {
                    let ch_len = utf8_len(b);
                    cell.push_str(&text[i..i + ch_len]);
                    check_cell_len!();
                    i += ch_len;
                }
            },
            State::QuoteInQuoted => match b {
                b'"' => {
                    cell.push('"');
                    state = State::Quoted;
                    i += 1;
                    check_cell_len!();
                }
                b',' => {
                    push_cell(&mut cells, &mut cell, limits)?;
                    state = State::FieldStart;
                    i += 1;
                }
                b'\n' => {
                    push_cell(&mut cells, &mut cell, limits)?;
                    finish_record(&mut records, &mut cells, limits, record_start, line, i + 1)?;
                    line += 1;
                    record_start = line;
                    pending = false;
                    state = State::FieldStart;
                    i += 1;
                }
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        push_cell(&mut cells, &mut cell, limits)?;
                        finish_record(&mut records, &mut cells, limits, record_start, line, i + 2)?;
                        line += 1;
                        record_start = line;
                        pending = false;
                        state = State::FieldStart;
                        i += 2;
                    } else {
                        return Err(ParseError::LoneCr { line });
                    }
                }
                _ => return Err(ParseError::UnexpectedAfterQuote { line }),
            },
        }
    }

    match state {
        State::Quoted => Err(ParseError::UnterminatedQuote {
            start_line: quote_start,
        }),
        State::QuoteInQuoted | State::Unquoted => {
            push_cell(&mut cells, &mut cell, limits)?;
            finish_record(
                &mut records,
                &mut cells,
                limits,
                record_start,
                line,
                bytes.len(),
            )
        }
        State::FieldStart => {
            // EOF: pending means input ended after a comma (trailing empty
            // cell) — but not after a terminator (pending reset there).
            if pending {
                push_cell(&mut cells, &mut cell, limits)?;
                finish_record(
                    &mut records,
                    &mut cells,
                    limits,
                    record_start,
                    line,
                    bytes.len(),
                )
            } else {
                Ok(())
            }
        }
    }
    .map(|_| records)
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}
