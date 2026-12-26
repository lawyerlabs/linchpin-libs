//! The closed field list and the canonical form of each value.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    InvoiceNumber,
    IssueDate,
    DueDate,
    VendorName,
    CustomerName,
    Currency,
    Subtotal,
    Tax,
    Total,
}

impl Field {
    pub const ALL: [Field; 9] = [
        Field::InvoiceNumber,
        Field::IssueDate,
        Field::DueDate,
        Field::VendorName,
        Field::CustomerName,
        Field::Currency,
        Field::Subtotal,
        Field::Tax,
        Field::Total,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Field::InvoiceNumber => "invoice_number",
            Field::IssueDate => "issue_date",
            Field::DueDate => "due_date",
            Field::VendorName => "vendor_name",
            Field::CustomerName => "customer_name",
            Field::Currency => "currency",
            Field::Subtotal => "subtotal",
            Field::Tax => "tax",
            Field::Total => "total",
        }
    }

    pub fn is_money(self) -> bool {
        matches!(self, Field::Subtotal | Field::Tax | Field::Total)
    }
}

pub const CURRENCIES: [&str; 4] = ["CAD", "USD", "EUR", "GBP"];

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The canonical form, or `None` if the text is not a valid value.
pub fn normalize(field: Field, raw: &str) -> Option<String> {
    match field {
        Field::IssueDate | Field::DueDate => date(raw.trim()),
        Field::Subtotal | Field::Tax | Field::Total => money(raw.trim()),
        Field::Currency => currency(raw.trim()),
        Field::InvoiceNumber | Field::VendorName | Field::CustomerName => text(raw),
    }
}

/// Lower case, single spaces, and no final full stop or comma, so that
/// "Acme Ltd" and "ACME Ltd." are the same name.
fn text(raw: &str) -> Option<String> {
    let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = joined.trim_end_matches(['.', ',']).to_lowercase();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn currency(raw: &str) -> Option<String> {
    CURRENCIES
        .iter()
        .find(|code| raw.eq_ignore_ascii_case(code))
        .map(|code| (*code).to_owned())
}

/// An unsigned number of `min..=max` ASCII digits and nothing else.
fn digits(raw: &str, min: usize, max: usize) -> Option<u64> {
    let valid = (min..=max).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit());
    if valid { raw.parse().ok() } else { None }
}

fn date(raw: &str) -> Option<String> {
    let iso: Vec<&str> = raw.split('-').collect();
    if let [year, month, day] = iso[..] {
        return calendar(
            digits(year, 4, 4)?,
            digits(month, 2, 2)?,
            digits(day, 2, 2)?,
        );
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    let [first, second, year] = words[..] else {
        return None;
    };
    let year = digits(year, 4, 4)?;
    match month(second) {
        Some(month) => calendar(year, month, digits(first, 1, 2)?),
        None => {
            let day = second.strip_suffix(',').unwrap_or(second);
            calendar(year, month(first)?, digits(day, 1, 2)?)
        }
    }
}

/// A full English month name or its first three letters.
fn month(raw: &str) -> Option<u64> {
    let position = MONTHS.iter().position(|name| {
        raw.eq_ignore_ascii_case(name)
            || name
                .get(..3)
                .is_some_and(|short| raw.eq_ignore_ascii_case(short))
    })?;
    u64::try_from(position + 1).ok()
}

pub fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 31,
    }
}

fn calendar(year: u64, month: u64, day: u64) -> Option<String> {
    let valid = (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month);
    valid.then(|| format!("{year:04}-{month:02}-{day:02}"))
}

fn money(raw: &str) -> Option<String> {
    let bare = strip_code(raw).trim_matches(|c: char| c.is_whitespace() || "$€£".contains(c));
    let (whole, cents) = match bare.split_once('.') {
        Some((whole, cents)) => (whole, cents),
        None => (bare, "0"),
    };
    let scale = if cents.len() == 1 { 10 } else { 1 };
    let cents = digits(cents, 1, 2)? * scale;
    let whole = digits(&ungroup(whole)?, 1, 12)?;
    Some(format!("{whole}.{cents:02}"))
}

/// Remove one currency code from the start or the end.
fn strip_code(raw: &str) -> &str {
    let start = raw.get(..3);
    if start.is_some_and(|code| currency(code).is_some()) {
        return raw.get(3..).unwrap_or_default();
    }
    let split = raw.len().saturating_sub(3);
    let end = raw.get(split..);
    if end.is_some_and(|code| currency(code).is_some()) {
        return raw.get(..split).unwrap_or_default();
    }
    raw
}

/// Remove thousands commas if each one is in the correct place.
fn ungroup(whole: &str) -> Option<String> {
    let mut groups = whole.split(',');
    let first = groups.next()?;
    let mut rest = groups.peekable();
    if rest.peek().is_some() && !(1..=3).contains(&first.len()) {
        return None;
    }
    let mut joined = first.to_owned();
    for group in rest {
        if group.len() != 3 {
            return None;
        }
        joined.push_str(group);
    }
    Some(joined)
}
