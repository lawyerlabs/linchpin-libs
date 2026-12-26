use extraction_m0::schema::{Field, normalize};

fn check(field: Field, cases: &[(&str, Option<&str>)]) {
    for (raw, want) in cases {
        assert_eq!(normalize(field, raw).as_deref(), *want, "{field:?} {raw:?}");
    }
}

#[test]
fn money_has_one_form() {
    check(
        Field::Total,
        &[
            ("$1,234.50", Some("1234.50")),
            ("CAD 99", Some("99.00")),
            ("99.5 cad", Some("99.50")),
            ("€5", Some("5.00")),
            ("€1,250.00", Some("1250.00")),
            ("£ 12,345,678.90", Some("12345678.90")),
            ("0.07", Some("0.07")),
        ],
    );
}

#[test]
fn bad_money_is_refused() {
    let bad = [
        "",
        "$",
        "CAD",
        "-5",
        "(5.00)",
        "1,23",
        "1234,567.00",
        "1,234.5,0",
        ",123",
        "1.234",
        "1.",
        ".50",
        "1.2.3",
        "12€5",
        "é1",
        "13%",
        "5 x 3",
        "USD CAD 5",
        "99999999999999999999999",
    ];
    for raw in bad {
        assert_eq!(normalize(Field::Total, raw), None, "{raw:?}");
    }
}

#[test]
fn dates_have_one_form() {
    check(
        Field::DueDate,
        &[
            ("2026-03-04", Some("2026-03-04")),
            ("4 March 2026", Some("2026-03-04")),
            ("March 4, 2026", Some("2026-03-04")),
            ("04 mar 2026", Some("2026-03-04")),
            ("29 Feb 2024", Some("2024-02-29")),
            ("29 Feb 2000", Some("2000-02-29")),
            ("2026-02-29", None),
            ("1900-02-29", None),
            ("31 April 2026", None),
            ("2026-13-01", None),
            ("2026-01-00", None),
            ("03/04/2026", None),
            ("3 Mar 26", None),
            ("+3 March 2026", None),
            ("3 Marc 2026", None),
            ("mé 3 2026", None),
        ],
    );
}

#[test]
fn a_currency_needs_a_code() {
    check(
        Field::Currency,
        &[
            ("cad", Some("CAD")),
            (" EUR ", Some("EUR")),
            ("$", None),
            ("JPY", None),
        ],
    );
}

#[test]
fn names_ignore_case_spaces_and_final_stop() {
    check(
        Field::VendorName,
        &[
            ("  Bélanger  & Roy\nInc. ", Some("bélanger & roy inc")),
            ("BÉLANGER & ROY INC", Some("bélanger & roy inc")),
            (" . ", None),
        ],
    );
    assert_ne!(
        normalize(Field::InvoiceNumber, "A-1"),
        normalize(Field::InvoiceNumber, "A1")
    );
}

#[test]
fn no_input_causes_a_panic() {
    for field in Field::ALL {
        for raw in [
            "",
            " ",
            "é",
            "éé",
            "€€€",
            "a€",
            "€5",
            "Zoë",
            "日本語",
            "-",
            "--",
            ",",
            ".",
        ] {
            let _ = normalize(field, raw);
        }
    }
}
