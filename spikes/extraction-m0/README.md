# M0 extraction spike

Measures whether a local model can extract invoice facts well enough to build the extraction crate
(lawyerlabs/linchpin-libs#32). It is a detached package, so workspace builds and CI do not include it.

**All data is synthetic.** Every name, address, number and amount is invented.

## Run

```sh
cargo run --release -- --endpoint http://127.0.0.1:PORT --model NAME --split dev --out report.json
```

- Change the prompt only from `dev` results (12 documents). Use `test` (48 documents) for the reported result.
- Add `--latency-valid` only if no other work uses the machine. Without it, the latency gate is not evaluated.
- `--dump` adds the raw replies to the report. `--print` shows the documents and answers, without a model.
- Each reply is saved in `FILE.replies.jsonl`. Run the same command again to continue a stopped run.
- The endpoint must be a loopback IP address.

## Evidence rules

A fact is accepted only if its quote occurs exactly once on the named page and contains the value.
The value can have another form with the same meaning, for example `2026-03-04` for `4 March 2026`.

## Metrics

| Metric | Definition | Gate |
|---|---|---|
| F1 | Micro F1 over 9 fields. A wrong value is a false positive and a false negative. | ≥ 0.80 |
| Unsupported rate | Accepted facts that are wrong, or that have no answer, divided by all accepted facts | < 1% |
| p95 | Nearest rank of request time divided by pages, failures included | ≤ 5 s/page |

Names ignore case, repeated spaces and a final full stop.

## Limits

- OCR damage is simulated in text. No scanned page is used.
- English invoices only, one or two pages, no line items.
- The layouts come from one generator, so real invoices will vary more.
- With about 400 accepted facts, zero errors is weak evidence for a true rate below 1%.
- The client cannot set the temperature, so results can change between runs.
