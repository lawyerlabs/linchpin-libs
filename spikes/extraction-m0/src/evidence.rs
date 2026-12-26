//! Parse a model reply and accept a fact only if its quote supports it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schema::{Field, normalize};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub value: String,
    pub page: usize,
    pub quote: String,
}

/// serde refuses unknown and duplicate keys. A missing key is an abstention.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Reply {
    invoice_number: Option<Claim>,
    issue_date: Option<Claim>,
    due_date: Option<Claim>,
    vendor_name: Option<Claim>,
    customer_name: Option<Claim>,
    currency: Option<Claim>,
    subtotal: Option<Claim>,
    tax: Option<Claim>,
    total: Option<Claim>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    BadPage,
    QuoteMissing,
    QuoteNotUnique,
    ValueNotInQuote,
    NotNormalizable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// `span` is the byte range of the quote on the page.
    Accepted {
        value: String,
        page: usize,
        span: (usize, usize),
        quote: String,
    },
    Abstained,
    /// `value` is the normalized claim, if it has one.
    Rejected {
        reason: Reason,
        value: Option<String>,
    },
}

pub type Facts = BTreeMap<Field, Outcome>;

/// `None` means that the reply does not have the required form.
pub fn parse(response: &str, pages: &[String]) -> Option<Facts> {
    let text = unfence(response);
    if !has_objects_only(text) {
        return None;
    }
    let reply: Reply = serde_json::from_str(text).ok()?;
    let claims = [
        (Field::InvoiceNumber, reply.invoice_number),
        (Field::IssueDate, reply.issue_date),
        (Field::DueDate, reply.due_date),
        (Field::VendorName, reply.vendor_name),
        (Field::CustomerName, reply.customer_name),
        (Field::Currency, reply.currency),
        (Field::Subtotal, reply.subtotal),
        (Field::Tax, reply.tax),
        (Field::Total, reply.total),
    ];
    let facts = claims.into_iter().map(|(field, claim)| {
        let outcome = claim.map_or(Outcome::Abstained, |claim| check(field, claim, pages));
        (field, outcome)
    });
    Some(facts.collect())
}

/// serde also reads a struct from an array, which is not the required form.
fn has_objects_only(text: &str) -> bool {
    serde_json::from_str::<serde_json::Map<String, Value>>(text).is_ok_and(|map| {
        map.values()
            .all(|value| value.is_null() || value.is_object())
    })
}

fn unfence(response: &str) -> &str {
    let text = response.trim();
    text.strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|inner| inner.strip_suffix("```"))
        .unwrap_or(text)
}

pub fn check(field: Field, claim: Claim, pages: &[String]) -> Outcome {
    let value = normalize(field, &claim.value);
    match locate(field, &claim, value.as_deref(), pages) {
        Ok((value, span)) => Outcome::Accepted {
            value,
            page: claim.page,
            span,
            quote: claim.quote,
        },
        Err(reason) => Outcome::Rejected { reason, value },
    }
}

fn locate(
    field: Field,
    claim: &Claim,
    value: Option<&str>,
    pages: &[String],
) -> Result<(String, (usize, usize)), Reason> {
    let page = claim
        .page
        .checked_sub(1)
        .and_then(|index| pages.get(index))
        .ok_or(Reason::BadPage)?;
    let start = unique_start(page, &claim.quote)?;
    let value = value.ok_or(Reason::NotNormalizable)?;
    if !supports(field, &claim.quote, &claim.value, value) {
        return Err(Reason::ValueNotInQuote);
    }
    Ok((value.to_owned(), (start, start + claim.quote.len())))
}

/// Overlapping occurrences count, so `aa` is not unique in `aaa`.
fn unique_start(page: &str, quote: &str) -> Result<usize, Reason> {
    if quote.trim().is_empty() {
        return Err(Reason::QuoteMissing);
    }
    let mut starts = page
        .char_indices()
        .map(|(index, _)| index)
        .filter(|&index| {
            page.get(index..)
                .is_some_and(|rest| rest.starts_with(quote))
        });
    let first = starts.next().ok_or(Reason::QuoteMissing)?;
    match starts.next() {
        Some(_) => Err(Reason::QuoteNotUnique),
        None => Ok(first),
    }
}

/// The quote contains the value as written, or in another form that has the
/// same normalized value.
fn supports(field: Field, quote: &str, raw: &str, normalized: &str) -> bool {
    contains_token(field, &fold(quote), &fold(raw)) || has_equal_window(field, quote, normalized)
}

fn fold(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `100.00` is not a token of `1,100.00`, and `204` is not one of `INV-204`.
fn contains_token(field: Field, quote: &str, value: &str) -> bool {
    !value.is_empty()
        && quote.match_indices(value).any(|(start, found)| {
            let before = quote.get(..start).unwrap_or_default();
            let after = quote.get(start + found.len()..).unwrap_or_default();
            let negative = field.is_money() && before.ends_with(['-', '(', '\u{2212}']);
            !negative && !continues(before.chars().rev()) && !continues(after.chars())
        })
}

/// True if the token goes on past this edge.
fn continues(mut outward: impl Iterator<Item = char>) -> bool {
    match outward.next() {
        Some(c) if c.is_alphanumeric() => true,
        Some('.' | ',' | '-' | '/') => outward.next().is_some_and(char::is_alphanumeric),
        _ => false,
    }
}

const LONGEST_WINDOW: usize = 8;

fn has_equal_window(field: Field, quote: &str, normalized: &str) -> bool {
    let words: Vec<&str> = quote.split_whitespace().collect();
    (1..=words.len().min(LONGEST_WINDOW)).any(|size| {
        words.windows(size).any(|window| {
            let joined = window.join(" ");
            let candidate = joined.trim_end_matches([':', ';', ',', '.']);
            normalize(field, candidate).as_deref() == Some(normalized)
        })
    })
}
