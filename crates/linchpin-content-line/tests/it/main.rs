use linchpin_content_line::{Limits, ParseError, parse, parse_default};

#[test]
fn simple_and_grouped_lines() {
    let lines = parse_default("BEGIN:VEVENT\r\nitem.UID:abc-123\r\nEND:VEVENT\r\n").unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].name, "BEGIN");
    assert_eq!(lines[0].group, None);
    assert_eq!(lines[1].group.as_deref(), Some("item"));
    assert_eq!(lines[1].name, "UID");
    assert_eq!(lines[1].value, "abc-123");
    assert_eq!((lines[1].start_line, lines[1].end_line), (2, 2));
}

#[test]
fn folding_joins_and_reports_original_range() {
    let lines = parse_default("DESCRIPTION:Hello\r\n  world\r\n\tagain\r\nX-NEXT:1\r\n").unwrap();
    assert_eq!(lines[0].value, "Hello worldagain");
    assert_eq!((lines[0].start_line, lines[0].end_line), (1, 3));
    assert_eq!(lines[1].start_line, 4);
}

#[test]
fn unicode_folding_preserves_text_and_physical_range() {
    let lines = parse_default("FN:Zoë\r\n 例\r\n").unwrap();
    assert_eq!(lines[0].value, "Zoë例");
    assert_eq!((lines[0].start_line, lines[0].end_line), (1, 2));
}

#[test]
fn quoted_parameter_with_separators() {
    let lines = parse_default("ATTENDEE;CN=\"Doe, John: Dr\";ROLE=REQ:mailto:a@b\r\n").unwrap();
    assert_eq!(lines[0].parameters[0].name, "CN");
    assert_eq!(lines[0].parameters[0].raw_value, "\"Doe, John: Dr\"");
    assert_eq!(lines[0].parameters[1].raw_value, "REQ");
    assert_eq!(lines[0].value, "mailto:a@b");
}

#[test]
fn multi_value_parameter_and_raw_value_preserved() {
    let lines = parse_default("X-P;K=a,b,c:raw;value:kept\r\n").unwrap();
    assert_eq!(lines[0].parameters[0].raw_value, "a,b,c");
    assert_eq!(lines[0].value, "raw;value:kept");
}

#[test]
fn vcard_parameter_comma_stays_in_the_raw_value() {
    let lines = parse_default("ADR;LABEL=123 Main St, Suite 5:;;;;;;\r\n").unwrap();
    assert_eq!(lines[0].parameters[0].raw_value, "123 Main St, Suite 5");
}

#[test]
fn malformed_inputs_rejected() {
    for bad in [
        "NO-COLON\r\n",
        " leading-continuation\r\n",
        "X;P=\"unterminated:1\r\n",
        "X;P=1;BADPARAM:1\r\n",
        ".X:1\r\n",
        "X.Y.Z:1\r\n",
        "BAD NAME:1\r\n",
        "X:1\n",
        "X:1",
        "\r\n",
        "X;P=\"a\"b:1\r\n",
    ] {
        assert!(parse_default(bad).is_err(), "accepted: {bad:?}");
    }
    assert!(matches!(
        parse_default("X:1\n"),
        Err(ParseError::Malformed { line: 1, .. })
    ));
}

#[test]
fn parameter_values_can_contain_equals_or_be_empty() {
    let lines = parse_default("X;P=a=b,:value\r\n").unwrap();
    assert_eq!(lines[0].parameters[0].raw_value, "a=b,");
}

#[test]
fn limits_enforced() {
    let limits = Limits {
        max_unfolded_line_bytes: 5,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X:123456\r\n", &limits),
        Err(ParseError::UnfoldedLineTooLong { .. })
    ));
    let limits = Limits {
        max_input_bytes: 3,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X:1\r\n", &limits),
        Err(ParseError::InputTooLarge { .. })
    ));
    let limits = Limits {
        max_segments_per_parameter: 1,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X;P=a,b:1\r\n", &limits),
        Err(ParseError::TooManyParameterSegments { .. })
    ));
    let limits = Limits {
        max_parameters: 1,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X;P=a;Q=b:1\r\n", &limits),
        Err(ParseError::TooManyParameters { .. })
    ));
    let limits = Limits {
        max_physical_lines: 1,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X:1\r\nY:2\r\n", &limits),
        Err(ParseError::TooManyPhysicalLines { .. })
    ));
}

#[test]
fn physical_line_limit_stops_before_reading_the_rest() {
    let limits = Limits {
        max_physical_lines: 1,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X:1\r\nY:2\r\nunterminated", &limits),
        Err(ParseError::TooManyPhysicalLines {
            limit: 1,
            actual: 2
        })
    ));
}

#[test]
fn folded_line_error_identifies_content_line_start() {
    let limits = Limits {
        max_unfolded_line_bytes: 4,
        ..Limits::default()
    };
    assert!(matches!(
        parse("X:1\r\n 234\r\n", &limits),
        Err(ParseError::UnfoldedLineTooLong { line: 1, .. })
    ));
}

#[test]
fn empty_input_is_empty() {
    assert!(parse_default("").unwrap().is_empty());
}
