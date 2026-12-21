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
                        assert!(record.byte_range.start < record.byte_range.end);
                        assert!(record.byte_range.end <= input.len());
                        assert!(input.is_char_boundary(record.byte_range.start));
                        assert!(input.is_char_boundary(record.byte_range.end));
                        if index > 0 {
                            assert!(records[index - 1].end_line < record.start_line);
                            assert_eq!(records[index - 1].byte_range.end, record.byte_range.start);
                        } else {
                            assert_eq!(record.byte_range.start, 0);
                        }
                    }
                    if let Some(last) = records.last() {
                        assert_eq!(last.byte_range.end, input.len());
                    }
                }
            }
        }
    }
}

fn assert_ranges(input: &[u8], expected: &[(usize, usize)]) {
    let r = parse(input, &Limits::default()).expect("parse ok");
    let got: Vec<(usize, usize)> = r
        .iter()
        .map(|x| (x.byte_range.start, x.byte_range.end))
        .collect();
    assert_eq!(got, expected);
    for (prev, cur) in r.windows(2).map(|w| (&w[0], &w[1])) {
        assert_eq!(prev.byte_range.end, cur.byte_range.start, "contiguous");
    }
    if let Some(last) = r.last() {
        assert_eq!(last.byte_range.end, input.len(), "EOF ends at input length");
    }
}

#[test]
fn byte_ranges_raw_slices_and_contiguity() {
    let input = b"a,b\r\nc,d\n";
    assert_ranges(input, &[(0, 5), (5, 9)]);
    assert_eq!(&input[p("a,b\r\nc,d\n")[0].byte_range.clone()], b"a,b\r\n");
    // Quoted multiline, embedded CRLF preserved, terminator included.
    let input = "a,\"x\r\ny\"\r\nlast".as_bytes();
    let r = p("a,\"x\r\ny\"\r\nlast");
    assert_eq!(r[0].byte_range, 0..10);
    assert_eq!(&input[r[0].byte_range.clone()], b"a,\"x\r\ny\"\r\n");
    assert_eq!(r[1].byte_range, 10..14);
    // LF quoted multiline + final unterminated.
    let r = p("\"one\ntwo\",x\ny");
    assert_eq!(r[0].byte_range, 0..12);
    assert_eq!(r[1].byte_range, 12..13);
    // Blank records and trailing empty cell.
    assert_ranges(b"\n\n", &[(0, 1), (1, 2)]);
    assert_ranges(b"a,\n", &[(0, 3)]);
    assert_ranges(b"a,", &[(0, 2)]);
    assert_ranges(b"a,b\r\nc,d", &[(0, 5), (5, 8)]);
}

#[test]
fn byte_ranges_bom_excluded_but_offsets_original() {
    assert!(
        parse(b"\xef\xbb\xbf", &Limits::default())
            .expect("bom only")
            .is_empty()
    );
    let input = b"\xef\xbb\xbfa,\"x\ny\"\r\nb,\xef\xbb\xbfc";
    let r = parse(input, &Limits::default()).expect("bom parse");
    assert_eq!(r[0].byte_range, 3..12);
    assert_eq!(&input[r[0].byte_range.clone()], b"a,\"x\ny\"\r\n");
    assert_eq!(r[1].byte_range, 12..18);
    assert_eq!(&input[r[1].byte_range.clone()], b"b,\xef\xbb\xbfc");
    // A marker at the start of a later record is field data, not a BOM.
    let later = b"a\n\xef\xbb\xbfc";
    let later_records = parse(later, &Limits::default()).expect("later record");
    assert_eq!(
        &later[later_records[1].byte_range.clone()],
        b"\xef\xbb\xbfc"
    );
    assert_eq!(later_records[1].cells, ["\u{feff}c"]);
    let double_bom = b"\xef\xbb\xbf\xef\xbb\xbfc";
    let records = parse(double_bom, &Limits::default()).expect("double BOM");
    assert_eq!(&double_bom[records[0].byte_range.clone()], b"\xef\xbb\xbfc");
    assert_eq!(records[0].cells, ["\u{feff}c"]);
    // Interior U+FEFF is data and counted in bytes.
    let r = parse(b"\xef\xbb\xbf\"a,b\",c", &Limits::default()).expect("quoted");
    assert_eq!(r[0].byte_range, 3..10);
    // Round-trip: re-parsing each raw slice (BOM-free) yields same cells.
    let input2 = b"\xef\xbb\xbf\"a,b\",c";
    for rec in &r {
        let again =
            parse(&input2[rec.byte_range.clone()], &Limits::default()).expect("slice parse");
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].cells, rec.cells);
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
