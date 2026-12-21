//! Syntax-level parser for iCalendar / vCard content lines.
//!
//! Behaviour is limited to the content-line syntax of RFC 5545 §3.1–3.2
//! and RFC 6350 §3.2: CRLF-terminated physical lines, folding (a line
//! beginning with SP/HTAB continues the previous line), and
//! `name *( ";" param ) ":" value` structure, including `group.name`
//! prefixes and quoted parameter values.
//!
//! This crate does **not** provide iCalendar or vCard semantics: no
//! component nesting, property/value decoding, text unescaping,
//! date/time parsing, or validity of property names / parameter names.
//! Property and parameter values are returned raw (unfolded only).
//! Nothing is decoded or invented.
//!
//! Malformed or unsupported syntax is rejected with a typed
//! [`ParseError`]. Where applicable, its line is the 1-based starting
//! physical line of the affected content line. Input is never
//! silently discarded. Callers bound hostile input with [`Limits`].
//!
//! No network access, no I/O, no dependencies.

#![forbid(unsafe_code)]

use std::fmt;

/// Caller-supplied bounds for hostile input. Defaults are conservative;
/// a caller that needs larger inputs must say so explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_physical_lines: usize,
    pub max_unfolded_line_bytes: usize,
    pub max_parameters: usize,
    pub max_segments_per_parameter: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 1_048_576,
            max_physical_lines: 10_000,
            max_unfolded_line_bytes: 16_384,
            max_parameters: 64,
            max_segments_per_parameter: 256,
        }
    }
}

/// One parameter: its name and complete raw value as written. A comma
/// can have different meanings in iCalendar and vCard, so the consumer
/// interprets separators and quotes using the property-specific grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    pub raw_value: String,
}

/// One unfolded content line, with the 1-based physical line range it
/// occupied in the original input (`start_line..=end_line`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLine {
    pub group: Option<String>,
    pub name: String,
    pub parameters: Vec<Parameter>,
    /// Raw value: unfolded, otherwise exactly as written.
    pub value: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    InputTooLarge {
        limit: usize,
        actual: usize,
    },
    TooManyPhysicalLines {
        limit: usize,
        /// Number observed at the first excess; further lines are not read.
        actual: usize,
    },
    UnfoldedLineTooLong {
        line: usize,
        limit: usize,
        actual: usize,
    },
    TooManyParameters {
        line: usize,
        limit: usize,
    },
    TooManyParameterSegments {
        line: usize,
        limit: usize,
    },
    Malformed {
        line: usize,
        message: &'static str,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { limit, actual } => {
                write!(f, "input is {actual} bytes, limit is {limit}")
            }
            Self::TooManyPhysicalLines { limit, actual } => {
                write!(f, "input has {actual} physical lines, limit is {limit}")
            }
            Self::UnfoldedLineTooLong {
                line,
                limit,
                actual,
            } => {
                write!(f, "line {line} unfolds to {actual} bytes, limit is {limit}")
            }
            Self::TooManyParameters { line, limit } => {
                write!(f, "line {line} has more than {limit} parameters")
            }
            Self::TooManyParameterSegments { line, limit } => {
                write!(f, "line {line} has more than {limit} parameter segments")
            }
            Self::Malformed { line, message } => write!(f, "line {line}: {message}"),
        }
    }
}

impl std::error::Error for ParseError {}

fn malformed(line: usize, message: &'static str) -> ParseError {
    ParseError::Malformed { line, message }
}

/// Token characters for names and unquoted parameter values: ALPHA,
/// DIGIT, `-` (RFC 5545 §3.1 `SAFE-CHAR` subset used for tokens;
/// RFC 6350 §3.2 `value` / `iana-token`).
fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn is_control(b: u8) -> bool {
    b < 0x20 && b != b'\t' || b == 0x7f
}

/// Split into physical lines, requiring CRLF termination. Returns
/// `(line_number, bytes_without_crlf)` pairs.
fn physical_lines<'a>(
    input: &'a str,
    limits: &Limits,
) -> Result<Vec<(usize, &'a str)>, ParseError> {
    if input.len() > limits.max_input_bytes {
        return Err(ParseError::InputTooLarge {
            limit: limits.max_input_bytes,
            actual: input.len(),
        });
    }
    let mut out = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let Some(pos) = rest.find("\r\n") else {
            return Err(malformed(out.len() + 1, "line is not terminated by CRLF"));
        };
        let line = &rest[..pos];
        if line.contains('\n') || line.contains('\r') {
            return Err(malformed(out.len() + 1, "bare CR or LF in line"));
        }
        if out.len() >= limits.max_physical_lines {
            return Err(ParseError::TooManyPhysicalLines {
                limit: limits.max_physical_lines,
                actual: out.len() + 1,
            });
        }
        out.push((out.len() + 1, line));
        rest = &rest[pos + 2..];
    }
    Ok(out)
}

/// Unfold: a physical line starting with SP/HTAB continues the
/// previous line; the CRLF and that one character are removed.
fn unfold(lines: Vec<(usize, &str)>, limits: &Limits) -> Result<Vec<ContentLine>, ParseError> {
    let mut unfolded: Vec<(usize, usize, String)> = Vec::new(); // start, end, text
    for (num, line) in lines {
        if line.starts_with(' ') || line.starts_with('\t') {
            let Some(prev) = unfolded.last_mut() else {
                return Err(malformed(num, "continuation line without a preceding line"));
            };
            prev.1 = num;
            prev.2.push_str(&line[1..]);
            if prev.2.len() > limits.max_unfolded_line_bytes {
                return Err(ParseError::UnfoldedLineTooLong {
                    line: prev.0,
                    limit: limits.max_unfolded_line_bytes,
                    actual: prev.2.len(),
                });
            }
        } else {
            if line.is_empty() {
                return Err(malformed(num, "empty content line"));
            }
            if line.len() > limits.max_unfolded_line_bytes {
                return Err(ParseError::UnfoldedLineTooLong {
                    line: num,
                    limit: limits.max_unfolded_line_bytes,
                    actual: line.len(),
                });
            }
            unfolded.push((num, num, line.to_owned()));
        }
    }
    unfolded
        .into_iter()
        .map(|(start, end, text)| parse_content_line(start, end, &text, limits))
        .collect()
}

/// Find the `:` separating name/params from value, skipping quoted
/// sections (quotes may appear only in parameter values).
fn value_delimiter(text: &str) -> Result<usize, &'static str> {
    let mut in_quote = false;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'"' => in_quote = !in_quote,
            b':' if !in_quote => return Ok(i),
            b';' | b'=' if in_quote => {}
            _ => {}
        }
    }
    if in_quote {
        Err("unterminated quoted parameter value")
    } else {
        Err("missing ':' separating name from value")
    }
}

fn parse_name(head: &str, line: usize) -> Result<(Option<String>, String), ParseError> {
    let (name_part, rest) = match head.split_once(';') {
        Some((n, r)) => (n, Some(r)),
        None => (head, None),
    };
    let _ = rest;
    if name_part.is_empty() {
        return Err(malformed(line, "empty property name"));
    }
    let (group, name) = match name_part.split_once('.') {
        Some((g, n)) => {
            if n.contains('.') || g.is_empty() || n.is_empty() {
                return Err(malformed(line, "invalid group.name prefix"));
            }
            (Some(g.to_owned()), n.to_owned())
        }
        None => (None, name_part.to_owned()),
    };
    if group
        .as_deref()
        .is_some_and(|g| !g.bytes().all(is_token_char))
        || !name.bytes().all(is_token_char)
    {
        return Err(malformed(line, "property or group name is not a token"));
    }
    Ok((group, name))
}

/// Split `a;b` style segments, respecting double quotes. Rejects
/// unterminated quotes and stray quotes handled by the value check.
fn split_unquoted(text: &str, delim: u8) -> Result<Vec<&str>, &'static str> {
    let mut parts = Vec::new();
    let mut in_quote = false;
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'"' => in_quote = !in_quote,
            d if d == delim && !in_quote => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if in_quote {
        return Err("unterminated quoted parameter value");
    }
    parts.push(&text[start..]);
    Ok(parts)
}

fn validate_param_value(raw: &str, line: usize) -> Result<(), ParseError> {
    if let Some(stripped) = raw.strip_prefix('"') {
        let Some(inner) = stripped.strip_suffix('"') else {
            return Err(malformed(line, "unterminated quoted parameter value"));
        };
        if inner.contains('"') || inner.bytes().any(is_control) {
            return Err(malformed(
                line,
                "invalid character in quoted parameter value",
            ));
        }
        return Ok(());
    }
    if raw.contains('"')
        || raw
            .bytes()
            .any(|b| is_control(b) || matches!(b, b';' | b':' | b','))
    {
        return Err(malformed(
            line,
            "invalid character in unquoted parameter value",
        ));
    }
    Ok(())
}

fn parse_parameters(
    head: &str,
    line: usize,
    limits: &Limits,
) -> Result<Vec<Parameter>, ParseError> {
    let Some((_, params_text)) = head.split_once(';') else {
        return Ok(Vec::new());
    };
    let segments = split_unquoted(params_text, b';').map_err(|m| malformed(line, m))?;
    if segments.len() > limits.max_parameters {
        return Err(ParseError::TooManyParameters {
            line,
            limit: limits.max_parameters,
        });
    }
    let mut out = Vec::with_capacity(segments.len());
    for segment in segments {
        let Some((name, values_text)) = segment.split_once('=') else {
            return Err(malformed(line, "parameter without '='"));
        };
        if name.is_empty() || !name.bytes().all(is_token_char) {
            return Err(malformed(line, "parameter name is not a token"));
        }
        let raw_values = split_unquoted(values_text, b',').map_err(|m| malformed(line, m))?;
        if raw_values.len() > limits.max_segments_per_parameter {
            return Err(ParseError::TooManyParameterSegments {
                line,
                limit: limits.max_segments_per_parameter,
            });
        }
        for raw in raw_values {
            validate_param_value(raw, line)?;
        }
        out.push(Parameter {
            name: name.to_owned(),
            raw_value: values_text.to_owned(),
        });
    }
    Ok(out)
}

fn parse_content_line(
    start: usize,
    end: usize,
    text: &str,
    limits: &Limits,
) -> Result<ContentLine, ParseError> {
    let delim = value_delimiter(text).map_err(|m| malformed(start, m))?;
    let (head, value) = text.split_at(delim);
    let value = &value[1..];
    if value.bytes().any(is_control) {
        return Err(malformed(start, "control character in value"));
    }
    let (group, name) = parse_name(head, start)?;
    let parameters = parse_parameters(head, start, limits)?;
    Ok(ContentLine {
        group,
        name,
        parameters,
        value: value.to_owned(),
        start_line: start,
        end_line: end,
    })
}

/// Parse a complete CRLF-terminated input into unfolded content
/// lines. Empty input yields an empty vector. Any malformed line
/// aborts the whole parse — partial results are never returned.
pub fn parse(input: &str, limits: &Limits) -> Result<Vec<ContentLine>, ParseError> {
    unfold(physical_lines(input, limits)?, limits)
}

/// Parse with default [`Limits`].
pub fn parse_default(input: &str) -> Result<Vec<ContentLine>, ParseError> {
    parse(input, &Limits::default())
}
