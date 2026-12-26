use std::collections::{BTreeMap, BTreeSet};

use extraction_m0::corpus::{Doc, Split, Tag, corpus, digest};
use extraction_m0::evidence::{Outcome, parse};
use extraction_m0::schema::Field;

fn split(split: Split) -> Vec<Doc> {
    corpus()
        .into_iter()
        .filter(|doc| doc.split == split)
        .collect()
}

/// Find a run of one to three lines that supports the answer.
fn claim(doc: &Doc, field: Field, gold: &str) -> Option<serde_json::Value> {
    doc.pages.iter().enumerate().find_map(|(index, page)| {
        let lines: Vec<&str> = page.split('\n').collect();
        (1..=3).find_map(|size| {
            lines.windows(size).find_map(|window| {
                let claim = serde_json::json!({
                    "value": gold, "page": index + 1, "quote": window.join("\n"),
                });
                let reply = serde_json::json!({ field.name(): claim.clone() });
                let facts = parse(&reply.to_string(), &doc.pages)?;
                matches!(facts[&field], Outcome::Accepted { .. }).then_some(claim)
            })
        })
    })
}

/// The best possible reply, built from the known answers.
pub fn perfect_reply(doc: &Doc) -> String {
    let claims: BTreeMap<&str, serde_json::Value> = doc
        .gold
        .iter()
        .map(|(field, gold)| {
            let value = gold.as_ref().map_or(serde_json::Value::Null, |gold| {
                claim(doc, *field, gold)
                    .unwrap_or_else(|| panic!("{} {field:?} {gold:?}\n{:?}", doc.id, doc.pages))
            });
            (field.name(), value)
        })
        .collect();
    serde_json::to_string(&claims).expect("JSON")
}

#[test]
fn sizes_and_ids() {
    let docs = corpus();
    let ids: BTreeSet<&str> = docs.iter().map(|doc| doc.id.as_str()).collect();
    assert_eq!(ids.len(), docs.len());
    assert_eq!(split(Split::Dev).len(), 12);
    assert_eq!(split(Split::Test).len(), 48);
}

#[test]
fn test_layouts_and_parties_are_mostly_new() {
    let layouts = |docs: &[Doc]| docs.iter().map(|doc| doc.layout).collect::<BTreeSet<_>>();
    let (dev, test) = (split(Split::Dev), split(Split::Test));
    assert_eq!(layouts(&test).len(), 8);
    assert!(layouts(&test).difference(&layouts(&dev)).count() >= 3);
    for field in [Field::InvoiceNumber, Field::VendorName, Field::CustomerName] {
        let values = |docs: &[Doc]| -> BTreeSet<String> {
            docs.iter()
                .filter_map(|doc| doc.gold[&field].clone())
                .collect()
        };
        assert!(values(&dev).is_disjoint(&values(&test)), "{field:?}");
    }
}

#[test]
fn each_tag_has_enough_test_documents() {
    let test = split(Split::Test);
    for tag in Tag::ALL {
        let count = test.iter().filter(|doc| doc.tags.contains(&tag)).count();
        assert!(count >= 6, "{tag:?} {count}");
    }
    assert!(test.iter().filter(|doc| doc.tags.is_empty()).count() >= 6);
}

#[test]
fn tags_change_the_answers() {
    for doc in corpus() {
        let has = |tag| doc.tags.contains(&tag);
        assert_eq!(doc.gold.len(), 9);
        assert_eq!(
            doc.gold[&Field::Total].is_none(),
            has(Tag::ConflictingTotal),
            "{}",
            doc.id
        );
        assert_eq!(
            doc.gold[&Field::IssueDate].is_none(),
            has(Tag::AmbiguousDate),
            "{}",
            doc.id
        );
        assert_eq!(doc.pages.len(), if has(Tag::MultiPage) { 2 } else { 1 });
    }
}

#[test]
fn an_unknown_currency_has_no_code_in_the_text() {
    let mut unknown = 0;
    for doc in corpus()
        .iter()
        .filter(|doc| doc.gold[&Field::Currency].is_none())
    {
        unknown += 1;
        for code in ["CAD", "USD", "EUR", "GBP"] {
            assert!(!doc.pages.concat().contains(code), "{}", doc.id);
        }
    }
    assert!(unknown >= 6);
}

#[test]
fn amounts_add_up() {
    for doc in corpus() {
        let cents = |field| {
            let gold: &Option<String> = &doc.gold[&field];
            gold.as_ref()
                .map(|text| text.replace('.', "").parse::<u64>().expect("cents"))
        };
        if let (Some(net), Some(tax), Some(total)) = (
            cents(Field::Subtotal),
            cents(Field::Tax),
            cents(Field::Total),
        ) {
            assert_eq!(net + tax, total, "{}", doc.id);
        }
    }
}

#[test]
fn the_corpus_is_stable() {
    assert_eq!(digest(&corpus()), digest(&corpus()));
    assert_ne!(digest(&corpus()), digest(&split(Split::Dev)));
}
