use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use extraction_m0::corpus::{Split, corpus};
use extraction_m0::run::{Conditions, Reply, ask, run};
use extraction_m0::score::Gate;
use linchpin_llm::ClientConfig;
use linchpin_llm_openai::OpenAiClient;

use crate::corpus::perfect_reply;

fn conditions() -> Conditions {
    Conditions {
        model: "mock".to_owned(),
        quant: None,
        hardware: None,
        latency_valid: true,
        dump: false,
    }
}

#[test]
fn a_perfect_model_gets_every_fact_in_both_splits() {
    let finished = run(&corpus(), &conditions(), |doc, _| {
        Ok(Reply {
            text: Some(perfect_reply(doc)),
            seconds: 1.0,
        })
    })
    .expect("run");
    let metrics = finished.metrics;
    assert_eq!(metrics.f1, Some(1.0));
    assert_eq!(
        (metrics.counts.false_positive, metrics.counts.false_negative),
        (0, 0)
    );
    assert_eq!(metrics.gate_latency, Gate::Pass);
}

#[test]
fn seconds_are_divided_by_pages() {
    let docs: Vec<_> = corpus()
        .into_iter()
        .filter(|doc| doc.pages.len() == 2)
        .collect();
    let finished = run(&docs, &conditions(), |_, _| {
        Ok(Reply {
            text: None,
            seconds: 8.0,
        })
    })
    .expect("run");
    assert_eq!(finished.metrics.p95_seconds_per_page, Some(4.0));
}

/// Read one request, then send `reply` as a stream, or close the connection.
fn serve(stream: TcpStream, reply: Option<&str>) {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    let mut line = String::new();
    while reader.read_line(&mut line).expect("header") > 2 {
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().expect("length");
        }
        line.clear();
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    let Some(reply) = reply else { return };
    let chunk = serde_json::json!({"choices": [{"delta": {"content": reply}}]});
    let text = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    write!(
        reader.into_inner(),
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
    .expect("reply");
}

#[test]
fn the_client_path_works_and_one_failure_does_not_stop_the_run() {
    let mut docs = corpus();
    docs.retain(|doc| doc.split == Split::Dev);
    docs.truncate(3);
    let replies = [
        Some(perfect_reply(&docs[0])),
        None,
        Some(perfect_reply(&docs[2])),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let server = thread::spawn(move || {
        for reply in &replies {
            let (stream, _) = listener.accept().expect("accept");
            serve(stream, reply.as_deref());
        }
    });
    let client = OpenAiClient::new(&endpoint, "mock", ClientConfig::default()).expect("client");
    let finished = run(&docs, &conditions(), |_, messages| {
        Ok(ask(&client, messages))
    })
    .expect("run");
    server.join().expect("server");
    assert_eq!(finished.metrics.documents, 3);
    assert_eq!(finished.metrics.transport_failures, 1);
    assert_eq!(finished.metrics.counts.false_positive, 0);
    assert_eq!(
        finished.report["documents"][0]["wrong"],
        serde_json::json!([])
    );
}
