#![forbid(unsafe_code)]

use std::error::Error;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use extraction_m0::corpus::{Split, corpus, digest};
use extraction_m0::journal::Journal;
use extraction_m0::prompt::PROMPT_VERSION;
use extraction_m0::run::{Conditions, ask, run};
use linchpin_llm::ClientConfig;
use linchpin_llm_openai::OpenAiClient;

const USAGE: &str = "usage: extraction-m0 --endpoint http://127.0.0.1:PORT --model NAME --out FILE
  [--split dev|test] [--limit N] [--quant TEXT] [--hardware TEXT] [--latency-valid] [--dump]
  extraction-m0 --print [--split dev|test]";

struct Options {
    endpoint: String,
    out: String,
    split: Split,
    limit: usize,
    print: bool,
    conditions: Conditions,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        endpoint: String::new(),
        out: String::new(),
        split: Split::Dev,
        limit: usize::MAX,
        print: false,
        conditions: Conditions {
            model: String::new(),
            quant: None,
            hardware: None,
            latency_valid: false,
            dump: false,
        },
    };
    while let Some(name) = args.next() {
        let mut value = || args.next().ok_or(format!("{name} needs a value"));
        match name.as_str() {
            "--endpoint" => options.endpoint = value()?,
            "--model" => options.conditions.model = value()?,
            "--out" => options.out = value()?,
            "--split" => options.split = split(&value()?)?,
            "--limit" => {
                options.limit = value()?.parse().map_err(|_| "--limit needs a number")?;
            }
            "--quant" => options.conditions.quant = Some(value()?),
            "--hardware" => options.conditions.hardware = Some(value()?),
            "--latency-valid" => options.conditions.latency_valid = true,
            "--dump" => options.conditions.dump = true,
            "--print" => options.print = true,
            _ => return Err(format!("unknown argument {name}")),
        }
    }
    let incomplete = [&options.endpoint, &options.out, &options.conditions.model]
        .iter()
        .any(|text| text.is_empty());
    if incomplete && !options.print {
        return Err("--endpoint, --model and --out are necessary".to_owned());
    }
    Ok(options)
}

fn split(name: &str) -> Result<Split, String> {
    match name {
        "dev" => Ok(Split::Dev),
        "test" => Ok(Split::Test),
        _ => Err("--split is dev or test".to_owned()),
    }
}

fn execute(options: &Options) -> Result<(), Box<dyn Error>> {
    let mut docs = corpus();
    docs.retain(|doc| doc.split == options.split);
    docs.truncate(options.limit);
    if options.print {
        for doc in &docs {
            println!(
                "##### {} {:?}\n{}\n{:?}\n",
                doc.id,
                doc.tags,
                doc.pages.join("\n\u{c}\n"),
                doc.gold
            );
        }
        return Ok(());
    }
    let model = &options.conditions.model;
    let client = OpenAiClient::new(&options.endpoint, model, ClientConfig::default())?;
    if Path::new(&options.out).exists() {
        return Err("the report file exists".into());
    }
    let key = serde_json::json!({
        "model": model,
        "quant": options.conditions.quant,
        "prompt_version": PROMPT_VERSION,
        "corpus_digest": digest(&docs),
    });
    let replies = format!("{}.replies.jsonl", options.out);
    let mut journal = Journal::open(Path::new(&replies), &key.to_string())?;
    let finished = run(&docs, &options.conditions, |doc, messages| {
        if let Some(reply) = journal.get(&doc.id) {
            return Ok(reply);
        }
        let reply = ask(&client, messages);
        journal.add(&doc.id, &reply)?;
        println!("{} {:.1} s", doc.id, reply.seconds);
        Ok(reply)
    })?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&options.out)?;
    file.write_all(serde_json::to_string_pretty(&finished.report)?.as_bytes())?;
    println!("{:#?}", finished.metrics);
    Ok(())
}

fn main() -> ExitCode {
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match execute(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
