# Chat turns

Use one in-memory `Session` per authorized conversation. The host owns access, identity, presentation, retention and transport. Serialize mutations per session. Hold the lock for admission and release it before doing I/O.

1. Authorize every send, retry and history read. Supply a normalized `Turn` with an opaque scope covering the actor, destination and authorization context. Include the approved generation settings, tool definitions and template revision in the identity supplied as `options`. Change scope or start a fresh session when approvals change.
2. Put only trusted instructions in `instructions`. Resolve each evidence reference to an immutable revision, locator and text. The model sees numbered passages and the question as JSON in one user message. Source identifiers stay local. With no evidence the question is plain text. The first accepted send binds the session to the scope, model and ordered source snapshot. A change requires a fresh session. Recheck access before resolving a one-based `Turn::citation` or disclosing any reply. Role separation cannot guarantee model obedience or citation support.
3. Call `begin` with a fail-closed guard. A rewrite or denial blocks dispatch. Only `Attempt::Dispatch` permits a provider call. An identical retry, even with the original revision after completion, returns the latest event for the same run. Reusing an ID with different input conflicts. New IDs fail when the receipt limit is reached. Regeneration uses a fresh ID. Receipts expire with the session. After process loss require a fresh start.
4. Poll `stop.requested()` in the provider callback and break when signalled. Call `progress` for ordered updates. Keep partial text private pending validation. Call `finish` on every terminal path, including cancellation, transport errors and refusal. Cancellation suppresses late output and cannot recall data already sent. A blocked read can continue until timeout.
5. Only pass `Outcome::Completed` after provider completion, renewed authorization and disclosure checks. Only accepted exchanges advance the revision. The host decides when to drop the session and manages any persistence separately.

## Budgets

The byte limit covers UTF-8 message content and separately bounds retained exchanges. The token counter receives the candidate messages including evidence. Count the full approved model template locally, including tool schemas, special tokens and the generation prefix. Return `None` for unsupported models or templates. With the optional `tokenizers` feature, load approved tokenizer JSON via `LocalTokenizer::new(model, bytes)` and call `tokenizer.count(model, &rendered)` inside the counter. Supply the exact rendered input. Padding and truncation are disabled.

The engine removes oldest whole pairs and recounts until input plus the output reserve fits. Oversized mandatory input or unknown counts fail before dispatch. `Request::omitted` includes previously evicted pairs. The reserve budgets context space. Configure generation limits separately. `Event::input_tokens` is the local count and `reported` is optional provider usage. The host owns pricing and allowances.

## Compatibility and examples

`Conversation::start` remains available for plain text with a trusted prefix. Migrate passages in prefixes or synthetic tool results to `Turn::evidence`. Handle `Message::Assistant` in exhaustive matches and preserve its role in history. See the [adapter migration notes](../linchpin-llm-openai/README.md) for required stream termination and optional usage.

Run these offline from the workspace root. The second example records dispatches for a manual assistant and a tutor using a synthetic character tokenizer. It prints only JSON Lines observations.

```sh
cargo run -q --offline --locked -p linchpin-chat --example manual
cargo run -q --offline --locked -p linchpin-chat --example conformance
```

Each v1 observation includes the conversation revision before dispatch and after each terminal outcome, the actual ordered events (run, sequence and kind), and checks outside this example's scope. Replays and rejected late completions emit no new events. Record the checkout revision alongside the output when comparing builds.
