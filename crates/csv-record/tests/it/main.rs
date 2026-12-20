use csv_record::{Limits, ParseError, parse};

fn p(s: &str) -> Vec<csv_record::Record> {
    parse(s.as_bytes(), &Limits::default()).expect("parse ok")
}
fn lines(r: &[csv_record::Record]) -> Vec<(usize, usize)> {
    r.iter().map(|x| (x.start_line, x.end_line)).collect()
}

#[test]
fn simple_crlf_and_final_without_newline() {
    let r = p("a,b\r\nc,d");
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].cells, ["a", "b"]);
    assert_eq!(r[1].cells, ["c", "d"]);
    assert_eq!(lines(&r), [(1, 1), (2, 2)]);
}

#[test]
fn quoted_comma_escaped_quote_embedded_crlf_and_lf() {
    let r = p("a,\"x,y\"\"z\r\nw\",b\nlast");
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].cells, ["a", "x,y\"z\r\nw", "b"]);
    assert_eq!(r[1].cells, ["last"]);
    assert_eq!(lines(&r), [(1, 2), (3, 3)]);
    let r = p("\"one\ntwo\",x");
    assert_eq!(r[0].cells, ["one\ntwo", "x"]);
    assert_eq!(lines(&r), [(1, 2)]);
}

#[test]
fn trailing_terminator_no_extra_record_empty_input_and_blank_line() {
    assert_eq!(p("a\n").len(), 1);
    assert!(p("").is_empty());
    let r = p("\n");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].cells, [""]);
    assert_eq!(lines(&r), [(1, 1)]);
}

#[test]
fn malformed_is_error_not_skipped() {
    assert_eq!(
        parse(b"\"unterminated", &Limits::default()),
        Err(ParseError::UnterminatedQuote { start_line: 1 })
    );
    assert!(matches!(
        parse(b"a\"b", &Limits::default()),
        Err(ParseError::BareQuote { .. })
    ));
    assert!(matches!(
        parse(b"\"a\"x", &Limits::default()),
        Err(ParseError::UnexpectedAfterQuote { .. })
    ));
    assert!(matches!(
        parse(b"a\rb", &Limits::default()),
        Err(ParseError::LoneCr { .. })
    ));
    assert_eq!(
        parse(b"\xff", &Limits::default()),
        Err(ParseError::InvalidUtf8)
    );
    // A leading BOM is an encoding marker, not field data or an error.
    assert_eq!(
        parse(b"\xef\xbb\xbfa", &Limits::default()).expect("bom parse")[0].cells,
        ["a"]
    );
    assert_eq!(
        parse(b"\"a\nb\",\"unterminated", &Limits::default()),
        Err(ParseError::UnterminatedQuote { start_line: 2 })
    );
    assert_eq!(
        parse(b"a,\"x\0y\"", &Limits::default()),
        Err(ParseError::ControlCharacter { line: 1 })
    );
}

#[test]
fn leading_bom_preserves_lines_fields_and_interior_feff() {
    // BOM-only behaves like empty input.
    assert!(
        parse(b"\xef\xbb\xbf", &Limits::default())
            .expect("bom only")
            .is_empty()
    );
    let r = parse(
        b"\xef\xbb\xbfa,\"x\ny\"\r\nb,\xef\xbb\xbfc",
        &Limits::default(),
    )
    .expect("bom parse");
    assert_eq!(r[0].cells, ["a", "x\ny"]);
    assert_eq!(r[1].cells, ["b", "\u{feff}c"]); // interior U+FEFF kept
    assert_eq!(lines(&r), [(1, 2), (3, 3)]);
    // Quoted first field after BOM.
    let r = parse(b"\xef\xbb\xbf\"a,b\",c", &Limits::default()).expect("quoted");
    assert_eq!(r[0].cells, ["a,b", "c"]);
    assert_eq!(lines(&r), [(1, 1)]);
    // Invalid UTF-8 after a BOM is still rejected.
    assert_eq!(
        parse(b"\xef\xbb\xbf\xff", &Limits::default()),
        Err(ParseError::InvalidUtf8)
    );
}

#[test]
fn bom_counts_toward_input_limit() {
    let lim = Limits {
        max_input_bytes: 3,
        ..Default::default()
    };
    assert!(matches!(
        parse(b"\xef\xbb\xbfa", &lim),
        Err(ParseError::InputTooLarge { .. })
    ));
    assert!(
        parse(b"\xef\xbb\xbf", &lim)
            .expect("bom only within limit")
            .is_empty()
    );
}

#[test]
fn unicode_and_adversarial_short_inputs_keep_valid_ranges() {
    assert_eq!(p("é,\"例\n二\"\n")[0].cells, ["é", "例\n二"]);
    let alphabet = ["a", ",", "\"", "\r", "\n", "é"];
    for a in alphabet {
        for b in alphabet {
            for c in alphabet {
                let input = format!("{a}{b}{c}");
                if let Ok(records) = parse(input.as_bytes(), &Limits::default()) {
                    for (index, record) in records.iter().enumerate() {
                        assert!(record.start_line <= record.end_line);
                        if index > 0 {
                            assert!(records[index - 1].end_line < record.start_line);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn limits_enforced() {
    let lim = Limits {
        max_input_bytes: 2,
        ..Default::default()
    };
    assert!(matches!(
        parse(b"abc", &lim),
        Err(ParseError::InputTooLarge { .. })
    ));
    let lim = Limits {
        max_records: 1,
        ..Default::default()
    };
    assert!(matches!(
        parse(b"a\nb", &lim),
        Err(ParseError::TooManyRecords { .. })
    ));
    let lim = Limits {
        max_cells_per_record: 1,
        ..Default::default()
    };
    assert!(matches!(
        parse(b"a,b", &lim),
        Err(ParseError::TooManyCells { .. })
    ));
    let lim = Limits {
        max_cell_bytes: 1,
        ..Default::default()
    };
    assert!(matches!(
        parse(b"ab", &lim),
        Err(ParseError::CellTooLarge { .. })
    ));
}
