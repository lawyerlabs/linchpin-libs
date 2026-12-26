use extraction_m0::evidence::{Outcome, Reason, parse};
use extraction_m0::schema::Field;

fn outcome(field: Field, value: &str, quote: &str, page: usize, text: &str) -> Outcome {
    let claim = serde_json::json!({ field.name(): {"value": value, "page": page, "quote": quote} });
    let facts = parse(&claim.to_string(), &[text.to_owned()]).expect("valid reply");
    facts[&field].clone()
}

fn reason(field: Field, value: &str, quote: &str, text: &str) -> Option<Reason> {
    match outcome(field, value, quote, 1, text) {
        Outcome::Rejected { reason, .. } => Some(reason),
        _ => None,
    }
}

#[test]
fn a_supported_value_has_a_byte_span() {
    let text = "Café\nTotal: $100.00";
    let got = outcome(Field::Total, "100.00", "Total: $100.00", 1, text);
    let Outcome::Accepted { value, span, .. } = got else {
        panic!("{got:?}");
    };
    assert_eq!(value, "100.00");
    assert_eq!(&text[span.0..span.1], "Total: $100.00");
}

#[test]
fn each_reason_can_occur() {
    let text = "Net 5.00\nTotal 5.00\nDate 03/04/2026";
    let bad_page = outcome(Field::Total, "5.00", "Total 5.00", 2, text);
    assert!(matches!(
        bad_page,
        Outcome::Rejected {
            reason: Reason::BadPage,
            ..
        }
    ));
    let zero_page = outcome(Field::Total, "5.00", "Total 5.00", 0, text);
    assert!(matches!(
        zero_page,
        Outcome::Rejected {
            reason: Reason::BadPage,
            ..
        }
    ));
    let total = |value, quote| reason(Field::Total, value, quote, text);
    assert_eq!(total("5.00", "Total: 5.00"), Some(Reason::QuoteMissing));
    assert_eq!(total("5.00", ""), Some(Reason::QuoteMissing));
    assert_eq!(total("5.00", "5.00"), Some(Reason::QuoteNotUnique));
    assert_eq!(total("6.00", "Total 5.00"), Some(Reason::ValueNotInQuote));
    assert_eq!(
        reason(Field::IssueDate, "03/04/2026", "Date 03/04/2026", text),
        Some(Reason::NotNormalizable)
    );
    assert_eq!(
        reason(Field::IssueDate, "2026-04-03", "Date 03/04/2026", text),
        Some(Reason::ValueNotInQuote)
    );
}

#[test]
fn overlapping_quotes_are_not_unique() {
    let got = reason(Field::VendorName, "aa", "aa", "aaa");
    assert_eq!(got, Some(Reason::QuoteNotUnique));
}

#[test]
fn part_of_a_token_is_not_support() {
    let total = |value, text| reason(Field::Total, value, text, text);
    let not_found = Some(Reason::ValueNotInQuote);
    assert_eq!(total("100.00", "Total 1,100.00"), not_found);
    assert_eq!(total("100", "Total 100.50"), not_found);
    assert_eq!(total("100.00", "Total -100.00"), not_found);
    assert_eq!(total("100.00", "Total (100.00)"), not_found);
    assert_eq!(total("100.00", "Total 100.00."), None);
    let number = |value, text| reason(Field::InvoiceNumber, value, text, text);
    assert_eq!(number("204", "No. INV-204"), not_found);
    assert_eq!(number("INV-204", "No. INV-204"), None);
}

#[test]
fn another_form_of_the_same_value_is_support() {
    let text = "Date: 4 March 2026\nTotal: CAD 1,250.00";
    assert_eq!(
        reason(Field::IssueDate, "2026-03-04", "Date: 4 March 2026", text),
        None
    );
    assert_eq!(
        reason(Field::Total, "1250.00", "Total: CAD 1,250.00", text),
        None
    );
    assert_eq!(
        reason(Field::Currency, "cad", "Total: CAD 1,250.00", text),
        None
    );
}

#[test]
fn reply_form_is_strict() {
    let pages = ["Total 5.00".to_owned()];
    let claim = r#"{"value":"5.00","page":1,"quote":"Total 5.00"}"#;
    let good = format!("{{\"total\":{claim}}}");
    for text in [
        good.clone(),
        format!("```json\n{good}\n```"),
        "{}".to_owned(),
    ] {
        assert!(parse(&text, &pages).is_some(), "{text}");
    }
    let bad = [
        String::new(),
        "[]".to_owned(),
        r#"{"total":["5.00",1,"Total 5.00"]}"#.to_owned(),
        format!("{good} done"),
        format!("Here: {good}"),
        format!("{{\"total\":{claim},\"total\":{claim}}}"),
        "{\"iban\":null}".to_owned(),
        "{\"total\":5}".to_owned(),
        "{\"total\":{\"value\":\"5.00\",\"page\":\"1\",\"quote\":\"x\"}}".to_owned(),
        "{\"total\":{\"value\":\"5.00\",\"page\":1}}".to_owned(),
    ];
    for text in bad {
        assert!(parse(&text, &pages).is_none(), "{text}");
    }
}

#[test]
fn a_missing_key_is_an_abstention() {
    let facts = parse("{\"total\":null}", &[]).expect("valid reply");
    assert_eq!(facts.len(), 9);
    assert!(facts.values().all(|outcome| *outcome == Outcome::Abstained));
}
