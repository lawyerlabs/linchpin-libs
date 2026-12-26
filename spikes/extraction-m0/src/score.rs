//! Compare accepted facts with the known answers and apply the M0 gates.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::corpus::{Doc, Gold, Tag};
use crate::evidence::{Facts, Outcome, Reason};
use crate::schema::Field;

pub const MIN_F1: f64 = 0.80;
pub const MAX_UNSUPPORTED: f64 = 0.01;
pub const MAX_P95_SECONDS: f64 = 5.0;

/// What one model request gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Facts(Facts),
    Malformed,
    TransportFailure,
}

pub struct Trial<'a> {
    pub doc: &'a Doc,
    pub answer: Answer,
    /// Request time divided by the page count.
    pub seconds_per_page: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub true_positive: usize,
    pub false_positive: usize,
    pub false_negative: usize,
    pub true_abstention: usize,
}

fn ratio(part: usize, whole: usize) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64)
}

impl Counts {
    /// A wrong value for a field that has an answer is both a false positive
    /// and a false negative.
    fn add(&mut self, gold: Option<&str>, value: Option<&str>) {
        match (gold, value) {
            (None, None) => self.true_abstention += 1,
            (Some(gold), Some(value)) if gold == value => self.true_positive += 1,
            (gold, value) => {
                self.false_positive += usize::from(value.is_some());
                self.false_negative += usize::from(gold.is_some());
            }
        }
    }

    pub fn accepted(&self) -> usize {
        self.true_positive + self.false_positive
    }

    pub fn precision(&self) -> Option<f64> {
        ratio(self.true_positive, self.accepted())
    }

    pub fn recall(&self) -> Option<f64> {
        ratio(self.true_positive, self.true_positive + self.false_negative)
    }

    pub fn f1(&self) -> Option<f64> {
        ratio(
            2 * self.true_positive,
            2 * self.true_positive + self.false_positive + self.false_negative,
        )
    }

    pub fn unsupported_rate(&self) -> Option<f64> {
        ratio(self.false_positive, self.accepted())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Pass,
    Fail,
    NotEvaluable,
}

fn gate(value: Option<f64>, passes: impl Fn(f64) -> bool) -> Gate {
    match value {
        None => Gate::NotEvaluable,
        Some(value) if passes(value) => Gate::Pass,
        Some(_) => Gate::Fail,
    }
}

#[derive(Debug, Serialize)]
pub struct Metrics {
    pub documents: usize,
    pub counts: Counts,
    pub accepted: usize,
    pub precision: Option<f64>,
    pub recall: Option<f64>,
    pub f1: Option<f64>,
    pub unsupported_rate: Option<f64>,
    /// The same rate for the claims before the evidence checks.
    pub raw_unsupported_rate: Option<f64>,
    pub p95_seconds_per_page: Option<f64>,
    pub malformed: usize,
    pub transport_failures: usize,
    pub rejections: BTreeMap<Reason, usize>,
    pub field_counts: BTreeMap<Field, Counts>,
    pub field_f1: BTreeMap<Field, Option<f64>>,
    pub tag_counts: BTreeMap<Tag, Counts>,
    pub tag_f1: BTreeMap<Tag, Option<f64>>,
    pub gate_f1: Gate,
    pub gate_unsupported: Gate,
    pub gate_latency: Gate,
}

/// The value that a consumer would see for this field.
pub fn accepted_value(answer: &Answer, field: Field) -> Option<&str> {
    match outcome(answer, field) {
        Some(Outcome::Accepted { value, .. }) => Some(value),
        _ => None,
    }
}

fn claimed_value(answer: &Answer, field: Field) -> Option<&str> {
    match outcome(answer, field) {
        Some(Outcome::Rejected { value, .. }) => value.as_deref(),
        _ => accepted_value(answer, field),
    }
}

fn outcome(answer: &Answer, field: Field) -> Option<&Outcome> {
    match answer {
        Answer::Facts(facts) => facts.get(&field),
        Answer::Malformed | Answer::TransportFailure => None,
    }
}

fn expected(gold: &Gold, field: Field) -> Option<&str> {
    gold.get(&field).and_then(Option::as_deref)
}

/// `latency_valid` is false when other work used the machine. The numbers
/// stay in the report, but the latency gate is not evaluated.
pub fn score(trials: &[Trial], latency_valid: bool) -> Metrics {
    let mut counts = Counts::default();
    let mut raw = Counts::default();
    let mut field_counts: BTreeMap<Field, Counts> = BTreeMap::new();
    let mut tag_counts: BTreeMap<Tag, Counts> = BTreeMap::new();
    let mut rejections: BTreeMap<Reason, usize> = BTreeMap::new();
    for trial in trials {
        for field in Field::ALL {
            let gold = expected(&trial.doc.gold, field);
            let value = accepted_value(&trial.answer, field);
            counts.add(gold, value);
            raw.add(gold, claimed_value(&trial.answer, field));
            field_counts.entry(field).or_default().add(gold, value);
            for tag in &trial.doc.tags {
                tag_counts.entry(*tag).or_default().add(gold, value);
            }
            if let Some(Outcome::Rejected { reason, .. }) = outcome(&trial.answer, field) {
                *rejections.entry(*reason).or_default() += 1;
            }
        }
    }
    let latencies: Vec<f64> = trials.iter().map(|trial| trial.seconds_per_page).collect();
    let p95 = p95(&latencies);
    let count = |answer: Answer| trials.iter().filter(|trial| trial.answer == answer).count();
    Metrics {
        documents: trials.len(),
        counts,
        accepted: counts.accepted(),
        precision: counts.precision(),
        recall: counts.recall(),
        f1: counts.f1(),
        unsupported_rate: counts.unsupported_rate(),
        raw_unsupported_rate: raw.unsupported_rate(),
        p95_seconds_per_page: p95,
        malformed: count(Answer::Malformed),
        transport_failures: count(Answer::TransportFailure),
        rejections,
        field_f1: f1_by_key(&field_counts),
        field_counts,
        tag_f1: f1_by_key(&tag_counts),
        tag_counts,
        gate_f1: gate(counts.f1(), |value| value >= MIN_F1),
        gate_unsupported: gate(counts.unsupported_rate(), |value| value < MAX_UNSUPPORTED),
        gate_latency: gate(p95.filter(|_| latency_valid), |value| {
            value <= MAX_P95_SECONDS
        }),
    }
}

fn f1_by_key<K: Copy + Ord>(counts: &BTreeMap<K, Counts>) -> BTreeMap<K, Option<f64>> {
    counts
        .iter()
        .map(|(key, counts)| (*key, counts.f1()))
        .collect()
}

/// Nearest rank: the smallest value that is not less than 95% of all values.
pub fn p95(values: &[f64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (sorted.len() * 95).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}
