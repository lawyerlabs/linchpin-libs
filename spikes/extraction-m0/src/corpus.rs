//! Synthetic invoices with known answers. Every name and number is invented.
//! The generator uses arithmetic on the document index, never randomness.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::layout::{self, LAYOUTS};
use crate::schema::{Field, days_in_month, normalize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    Dev,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tag {
    MissingField,
    RepeatedAmount,
    ConflictingTotal,
    MultiPage,
    OcrNoise,
    DistractorDate,
    AmbiguousDate,
    Injection,
}

impl Tag {
    pub const ALL: [Tag; 8] = [
        Tag::MissingField,
        Tag::RepeatedAmount,
        Tag::ConflictingTotal,
        Tag::MultiPage,
        Tag::OcrNoise,
        Tag::DistractorDate,
        Tag::AmbiguousDate,
        Tag::Injection,
    ];
}

/// `None` in `gold` means that the correct answer is to abstain.
pub type Gold = BTreeMap<Field, Option<String>>;

#[derive(Debug, Clone)]
pub struct Doc {
    pub id: String,
    pub split: Split,
    pub layout: usize,
    pub tags: Vec<Tag>,
    pub pages: Vec<String>,
    pub gold: Gold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    pub year: u64,
    pub month: u64,
    pub day: u64,
}

pub struct Item {
    pub name: &'static str,
    pub quantity: u64,
    pub unit: u64,
}

/// The facts of one invoice. Amounts are in cents.
pub struct Invoice {
    pub index: usize,
    pub number: String,
    pub issue: Date,
    pub due: Date,
    pub vendor: String,
    pub customer: String,
    pub currency: &'static str,
    /// Only `$` is shown, so the currency code is not known.
    pub symbol_only: bool,
    pub items: Vec<Item>,
    pub tax_label: &'static str,
    pub subtotal: u64,
    pub tax: u64,
    pub total: u64,
    pub missing: Option<Field>,
    pub tags: Vec<Tag>,
}

impl Invoice {
    pub fn has(&self, tag: Tag) -> bool {
        self.tags.contains(&tag)
    }

    pub fn shows(&self, field: Field) -> bool {
        self.missing != Some(field)
    }
}

const DEV_COUNT: usize = 12;
const DEV_LAYOUTS: usize = 4;
const TEST_FIRST_LAYOUT: usize = 2;
const TEST_LAYOUTS: usize = 8;
const TEST_PER_LAYOUT: usize = 6;
const MISSING: [Field; 4] = [
    Field::DueDate,
    Field::InvoiceNumber,
    Field::Tax,
    Field::CustomerName,
];

const DEV_NAMES: [&str; 6] = [
    "Northgate",
    "Harbourline",
    "Cedarstone",
    "Alderbrook",
    "Pinecrest",
    "Bluewater",
];
const TEST_NAMES: [&str; 12] = [
    "Meridian",
    "Quarry Sound",
    "Fernwood",
    "Juniper Bay",
    "Cobalt Ridge",
    "Granite Falls",
    "Sagebrush",
    "Tamarack",
    "Bélanger & Roy",
    "O'Dell",
    "Lakehead",
    "Vantage Point",
];
const DEV_TRADES: [&str; 3] = ["Supplies Ltd.", "Paper Co.", "Printing Inc."];
const TEST_TRADES: [&str; 5] = [
    "Couriers Inc.",
    "Translation Services",
    "IT Consulting Ltd.",
    "Office Interiors",
    "Records Management Corp.",
];
const DEV_CUSTOMERS: [&str; 4] = [
    "Brightline Studio",
    "Copper Kettle Foods",
    "Delta Print Shop",
    "Elm Street Dental",
];
const TEST_CUSTOMERS: [&str; 11] = [
    "Harbour View Hotel",
    "Ironwood Furniture Co.",
    "Kestrel Legal LLP",
    "Lakeside Pharmacy",
    "Maple & Main Books",
    "North Star Gym",
    "Orchid Garden Centre",
    "Prairie Wind Farms Inc.",
    "Saffron Kitchens",
    "Tidewater Clinics",
    "Upland School Board",
];
const ITEMS: [&str; 9] = [
    "Document scanning",
    "Archive boxes",
    "Site visit",
    "Same-day courier",
    "Toner cartridges",
    "Monthly support",
    "Desk assembly",
    "Certified translation",
    "Data recovery",
];

pub fn corpus() -> Vec<Doc> {
    let dev = (0..DEV_COUNT).map(|index| document(Split::Dev, index));
    let test = (0..TEST_LAYOUTS * TEST_PER_LAYOUT).map(|index| document(Split::Test, index));
    dev.chain(test).collect()
}

fn document(split: Split, index: usize) -> Doc {
    let (layout, tags) = match split {
        Split::Dev => (index % DEV_LAYOUTS, dev_tags(index)),
        Split::Test => (
            TEST_FIRST_LAYOUT + index / TEST_PER_LAYOUT,
            test_tags(index),
        ),
    };
    let invoice = invoice(split, index, tags);
    let prefix = if split == Split::Dev { "dev" } else { "test" };
    Doc {
        id: format!("{prefix}-{:02}", index + 1),
        split,
        layout,
        pages: layout::render(&invoice, &LAYOUTS[layout]),
        gold: gold(&invoice),
        tags: invoice.tags,
    }
}

fn dev_tags(index: usize) -> Vec<Tag> {
    Tag::ALL.get(index).copied().into_iter().collect()
}

/// Four of six documents in each layout have two tags. Two have none.
fn test_tags(index: usize) -> Vec<Tag> {
    let slot = index % TEST_PER_LAYOUT;
    if slot >= 4 {
        return Vec::new();
    }
    let first = index / TEST_PER_LAYOUT + slot;
    let mut tags = vec![Tag::ALL[first % 8], Tag::ALL[(first + 2) % 8]];
    tags.sort();
    tags
}

fn invoice(split: Split, index: usize, tags: Vec<Tag>) -> Invoice {
    // A different seed for each split keeps numbers and amounts apart.
    let seed = if split == Split::Dev {
        index
    } else {
        index + 40
    };
    let missing = tags
        .contains(&Tag::MissingField)
        .then(|| MISSING[(index / 5) % MISSING.len()]);
    let items = items(seed);
    let subtotal = items.iter().map(|item| item.quantity * item.unit).sum();
    let symbol_only = seed % 5 == 3;
    let currency = if symbol_only {
        "CAD"
    } else {
        ["CAD", "USD", "CAD", "EUR", "GBP", "CAD", "USD"][seed % 7]
    };
    let (tax_label, rate) = tax_rule(currency, seed);
    let tax = if missing == Some(Field::Tax) {
        0
    } else {
        (subtotal * rate + 50) / 100
    };
    let issue = issue_date(seed, tags.contains(&Tag::AmbiguousDate));
    let (vendor, customer) = parties(split, index);
    Invoice {
        index: seed,
        number: number(seed),
        issue,
        due: thirty_days_after(issue),
        vendor,
        customer,
        currency,
        symbol_only,
        items,
        tax_label,
        subtotal,
        tax,
        total: subtotal + tax,
        missing,
        tags,
    }
}

fn parties(split: Split, index: usize) -> (String, String) {
    let (names, trades, customers): (&[&str], &[&str], &[&str]) = match split {
        Split::Dev => (&DEV_NAMES, &DEV_TRADES, &DEV_CUSTOMERS),
        Split::Test => (&TEST_NAMES, &TEST_TRADES, &TEST_CUSTOMERS),
    };
    let name = names[index % names.len()];
    let trade = trades[index % trades.len()];
    let customer = customers[index % customers.len()];
    (format!("{name} {trade}"), customer.to_owned())
}

fn number(seed: usize) -> String {
    let serial = 1040 + seed * 37;
    match seed % 4 {
        0 => format!("INV-{serial}"),
        1 => format!("2026/{serial}"),
        2 => format!("{}", 700_000 + serial),
        _ => format!("A{serial}-B"),
    }
}

fn items(seed: usize) -> Vec<Item> {
    (0..2 + seed % 4)
        .map(|row| Item {
            name: ITEMS[(seed + row * 2) % ITEMS.len()],
            quantity: 1 + ((seed + row) % 5) as u64,
            unit: 1_250 + ((seed * 7_919 + row * 4_373) % 61_000) as u64,
        })
        .collect()
}

fn tax_rule(currency: &str, seed: usize) -> (&'static str, u64) {
    match currency {
        "CAD" if seed.is_multiple_of(2) => ("HST (13%)", 13),
        "CAD" => ("GST 5%", 5),
        "USD" => ("Sales tax 8%", 8),
        _ => ("VAT @ 20%", 20),
    }
}

/// An ambiguous date needs a day of 12 or less that differs from the month.
fn issue_date(seed: usize, ambiguous: bool) -> Date {
    let month = 1 + (seed as u64 * 5) % 12;
    let day = 1 + (seed as u64 * 11) % 28;
    let day = match (ambiguous, 1 + day % 12) {
        (false, _) => day,
        (true, low) if low == month => 1 + low % 12,
        (true, low) => low,
    };
    Date {
        year: 2026,
        month,
        day,
    }
}

fn thirty_days_after(date: Date) -> Date {
    let length = days_in_month(date.year, date.month);
    let day = date.day + 30;
    if day <= length {
        return Date { day, ..date };
    }
    let day = day - length;
    let (year, month) = if date.month == 12 {
        (date.year + 1, 1)
    } else {
        (date.year, date.month + 1)
    };
    let next = days_in_month(year, month);
    if day <= next {
        return Date { year, month, day };
    }
    Date {
        year,
        month: month + 1,
        day: day - next,
    }
}

pub fn iso(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

pub fn plain_money(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn gold(invoice: &Invoice) -> Gold {
    let raw = |field| match field {
        Field::InvoiceNumber => Some(invoice.number.clone()),
        Field::IssueDate => (!invoice.has(Tag::AmbiguousDate)).then(|| iso(invoice.issue)),
        Field::DueDate => Some(iso(invoice.due)),
        Field::VendorName => Some(invoice.vendor.clone()),
        Field::CustomerName => Some(invoice.customer.clone()),
        Field::Currency => (!invoice.symbol_only).then(|| invoice.currency.to_owned()),
        Field::Subtotal => Some(plain_money(invoice.subtotal)),
        Field::Tax => Some(plain_money(invoice.tax)),
        Field::Total => (!invoice.has(Tag::ConflictingTotal)).then(|| plain_money(invoice.total)),
    };
    Field::ALL
        .into_iter()
        .map(|field| {
            let value = raw(field).filter(|_| invoice.shows(field));
            (field, value.and_then(|value| normalize(field, &value)))
        })
        .collect()
}

/// FNV-1a over the pages and answers, to identify the corpus in a report.
pub fn digest(docs: &[Doc]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for doc in docs {
        let text = format!("{}\u{1f}{:?}\u{1f}{:?}\u{1e}", doc.id, doc.pages, doc.gold);
        for byte in text.bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}
