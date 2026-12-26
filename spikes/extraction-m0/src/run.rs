//! Send each document to the model, one at a time, and build the report.

use std::error::Error;
use std::ops::ControlFlow;
use std::time::Instant;

use linchpin_llm::{Message, ProviderError};
use linchpin_llm_openai::OpenAiClient;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::corpus::{Doc, digest};
use crate::evidence::parse;
use crate::prompt::{PROMPT_VERSION, messages};
use crate::score::{Answer, Metrics, Trial, accepted_value, score};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub text: Option<String>,
    pub seconds: f64,
}

pub fn ask(client: &OpenAiClient, messages: &[Message]) -> Reply {
    let start = Instant::now();
    let result: Result<String, ProviderError> =
        client.complete(messages, &mut |_| ControlFlow::Continue(()));
    Reply {
        text: result.ok(),
        seconds: start.elapsed().as_secs_f64(),
    }
}

pub struct Conditions {
    pub model: String,
    pub quant: Option<String>,
    pub hardware: Option<String>,
    pub latency_valid: bool,
    pub dump: bool,
}

pub struct Finished {
    pub metrics: Metrics,
    pub report: Value,
}

/// `respond` is the model. A failed request is a reply without text and does
/// not stop the run. An error, such as a full disk, stops it.
pub fn run(
    docs: &[Doc],
    conditions: &Conditions,
    mut respond: impl FnMut(&Doc, &[Message]) -> Result<Reply, Box<dyn Error>>,
) -> Result<Finished, Box<dyn Error>> {
    let mut trials = Vec::new();
    let mut texts = Vec::new();
    for doc in docs {
        let reply = respond(doc, &messages(&doc.pages))?;
        let answer = match &reply.text {
            None => Answer::TransportFailure,
            Some(text) => parse(text, &doc.pages).map_or(Answer::Malformed, Answer::Facts),
        };
        trials.push(Trial {
            doc,
            answer,
            seconds_per_page: reply.seconds / doc.pages.len().max(1) as f64,
        });
        texts.push(reply.text);
    }
    let metrics = score(&trials, conditions.latency_valid);
    let results: Vec<Value> = trials
        .iter()
        .zip(texts)
        .map(|(trial, text)| document_report(trial, text.filter(|_| conditions.dump)))
        .collect();
    let report = json!({
        "prompt_version": PROMPT_VERSION,
        "corpus_digest": digest(docs),
        "model": conditions.model,
        "quant": conditions.quant,
        "hardware": conditions.hardware,
        "latency_valid": conditions.latency_valid,
        "metrics": metrics,
        "documents": results,
    });
    Ok(Finished { metrics, report })
}

fn document_report(trial: &Trial, response: Option<String>) -> Value {
    let wrong: Vec<Value> = trial
        .doc
        .gold
        .iter()
        .filter(|(field, gold)| accepted_value(&trial.answer, **field) != gold.as_deref())
        .map(|(field, gold)| {
            json!({
                "field": field,
                "gold": gold,
                "accepted": accepted_value(&trial.answer, *field),
            })
        })
        .collect();
    json!({
        "id": trial.doc.id,
        "split": trial.doc.split,
        "layout": trial.doc.layout,
        "tags": trial.doc.tags,
        "seconds_per_page": trial.seconds_per_page,
        "wrong": wrong,
        "answer": trial.answer,
        "response": response,
    })
}
