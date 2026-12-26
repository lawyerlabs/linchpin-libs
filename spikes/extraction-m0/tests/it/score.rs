use extraction_m0::corpus::{Doc, Split, Tag};
use extraction_m0::evidence::{Outcome, Reason, parse};
use extraction_m0::schema::Field;
use extraction_m0::score::{Answer, Gate, Trial, p95, score};

const PAGE: &str = "Net 5.00\nTotal 6.00\nTotal B 7.00";

/// Subtotal 5.00 and total 6.00 are correct. All other fields are absent.
fn doc() -> Doc {
    let gold = Field::ALL.map(|field| {
        let value = match field {
            Field::Subtotal => Some("5.00".to_owned()),
            Field::Total => Some("6.00".to_owned()),
            _ => None,
        };
        (field, value)
    });
    Doc {
        id: "x".to_owned(),
        split: Split::Dev,
        layout: 0,
        tags: vec![Tag::OcrNoise],
        pages: vec![PAGE.to_owned()],
        gold: gold.into(),
    }
}

fn answer(claims: &[(&str, &str, &str)]) -> Answer {
    let body: Vec<String> = claims
        .iter()
        .map(|(field, value, quote)| {
            format!("\"{field}\":{{\"value\":\"{value}\",\"page\":1,\"quote\":\"{quote}\"}}")
        })
        .collect();
    let reply = format!("{{{}}}", body.join(","));
    Answer::Facts(parse(&reply, &[PAGE.to_owned()]).expect("valid reply"))
}

fn trial(doc: &Doc, answer: Answer) -> Trial<'_> {
    Trial {
        doc,
        answer,
        seconds_per_page: 1.0,
    }
}

fn near(value: Option<f64>, want: f64) {
    assert!(
        value.is_some_and(|value| (value - want).abs() < 1e-9),
        "{value:?} {want}"
    );
}

#[test]
fn counts_match_a_hand_calculation() {
    let doc = doc();
    // Subtotal is correct, total is wrong, and tax is not on the invoice.
    let claims = [
        ("subtotal", "5.00", "Net 5.00"),
        ("total", "7.00", "Total B 7.00"),
        ("tax", "6.00", "Total 6.00"),
    ];
    let metrics = score(&[trial(&doc, answer(&claims))], true);
    let counts = metrics.counts;
    assert_eq!((counts.true_positive, counts.false_positive), (1, 2));
    assert_eq!((counts.false_negative, counts.true_abstention), (1, 6));
    near(metrics.precision, 1.0 / 3.0);
    near(metrics.recall, 0.5);
    near(metrics.f1, 0.4);
    near(metrics.unsupported_rate, 2.0 / 3.0);
    near(metrics.tag_f1[&Tag::OcrNoise], 0.4);
    near(metrics.field_f1[&Field::Subtotal], 1.0);
    assert_eq!(metrics.field_f1[&Field::Currency], None);
    assert_eq!(
        (metrics.gate_f1, metrics.gate_unsupported),
        (Gate::Fail, Gate::Fail)
    );
}

#[test]
fn a_rejected_claim_counts_only_in_the_raw_rate() {
    let doc = doc();
    let claims = [
        ("subtotal", "5.00", "Net 5.00"),
        ("tax", "9.00", "Total 6.00"),
    ];
    let metrics = score(&[trial(&doc, answer(&claims))], true);
    near(metrics.unsupported_rate, 0.0);
    near(metrics.raw_unsupported_rate, 0.5);
    assert_eq!(metrics.rejections[&Reason::ValueNotInQuote], 1);
    assert_eq!(metrics.gate_unsupported, Gate::Pass);
}

#[test]
fn failures_are_missed_facts_and_never_nan() {
    let doc = doc();
    let trials = [
        trial(&doc, Answer::Malformed),
        trial(&doc, Answer::TransportFailure),
    ];
    let metrics = score(&trials, true);
    assert_eq!((metrics.malformed, metrics.transport_failures), (1, 1));
    assert_eq!(metrics.counts.false_negative, 4);
    near(metrics.f1, 0.0);
    assert_eq!(metrics.gate_f1, Gate::Fail);
    assert_eq!(metrics.gate_unsupported, Gate::NotEvaluable);
}

#[test]
fn an_empty_run_is_not_evaluable() {
    let metrics = score(&[], true);
    let gates = [
        metrics.gate_f1,
        metrics.gate_unsupported,
        metrics.gate_latency,
    ];
    assert_eq!(gates, [Gate::NotEvaluable; 3]);
}

#[test]
fn latency_counts_only_on_a_quiet_machine() {
    let doc = doc();
    let slow = Trial {
        doc: &doc,
        answer: Answer::Malformed,
        seconds_per_page: 5.1,
    };
    assert_eq!(
        score(std::slice::from_ref(&slow), true).gate_latency,
        Gate::Fail
    );
    let busy = score(&[slow], false);
    assert_eq!(busy.gate_latency, Gate::NotEvaluable);
    near(busy.p95_seconds_per_page, 5.1);
}

#[test]
fn p95_uses_nearest_rank() {
    let values: Vec<f64> = (1..=48).rev().map(f64::from).collect();
    near(p95(&values), 46.0);
    near(p95(&values[..20]), 47.0);
    near(p95(&[3.0]), 3.0);
    assert_eq!(p95(&[]), None);
}

#[test]
fn an_abstention_is_not_a_rejection() {
    let Answer::Facts(facts) = answer(&[]) else {
        panic!("facts");
    };
    assert!(facts.values().all(|outcome| *outcome == Outcome::Abstained));
}
