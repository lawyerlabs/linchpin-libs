//! One authorized scope, immutable source selection and destination per session.
use super::{Conversation, Error, Exchange, Request};
use linchpin_guard::{Message, Pipeline};
use linchpin_llm::{Completion, Usage};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Opaque host identifiers. Only the ordinal and untrusted text go to the model.
#[derive(Clone, Copy)]
pub struct Evidence<'a> {
    pub source: &'a str,
    pub revision: &'a str,
    pub locator: &'a str,
    pub text: &'a str,
}

/// Count the complete model input locally, including role delimiters, any
/// tool schemas and generation prefix. Return None for an unknown template.
/// A counter must be deterministic and must not send or persist the input.
pub struct TokenBudget<'a> {
    pub model: &'a str,
    pub context: usize,
    pub reserve_output: usize,
    pub count: &'a dyn Fn(&str, &[Message]) -> Option<usize>,
}

/// Host-authorized, normalized input. Set options to a stable identity for
/// generation parameters, approved tool definitions and template revision.
pub struct Turn<'a> {
    pub id: &'a str,
    pub expected: u64,
    pub scope: &'a str,
    pub options: &'a str,
    pub instructions: &'a str,
    pub question: &'a str,
    pub evidence: &'a [Evidence<'a>],
    pub budget: TokenBudget<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Started,
    Progress,
    Completed,
    Cancelled,
    Failed,
    Refused,
}

/// A replay returns the last observation without emitting another event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub run: u64,
    pub sequence: u64,
    pub phase: Phase,
    pub input_tokens: usize,
    pub reported: Option<Usage>,
}

pub enum Outcome {
    /// Provider completed and the host approved disclosure.
    Completed(Completion),
    Cancelled,
    Failed,
    Refused,
}

pub enum Attempt {
    Dispatch {
        request: Request,
        started: Event,
        stop: Stop,
    },
    Replay(Event),
}

/// Poll from a streaming sink. A provider may already have received the request.
#[derive(Clone)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

type Key = [u8; 32];

struct Receipt {
    input: Key,
    last: Event,
}

pub struct Session {
    history: Conversation,
    binding: Option<Key>,
    receipts: BTreeMap<Key, Receipt>,
    capacity: usize,
    running: Option<(Key, Stop)>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some((_, stop)) = &self.running {
            stop.0.store(true, Ordering::Release);
        }
    }
}

impl Session {
    /// Bound the receipts explicitly. When full, reject new IDs instead of
    /// evicting a receipt and silently dispatching its retry again.
    pub fn new(max_turns: usize, bytes: usize, max_attempts: usize) -> Self {
        Self {
            history: Conversation::new(max_turns, bytes),
            binding: None,
            receipts: BTreeMap::new(),
            capacity: max_attempts,
            running: None,
        }
    }

    pub fn revision(&self) -> u64 {
        self.history.revision()
    }

    /// Call only after the host has authorized access to this session.
    pub fn turns(&self) -> impl DoubleEndedIterator<Item = &Exchange> {
        self.history.turns()
    }

    /// Authorize on every call, including retries. Hold one exclusive borrow
    /// until dispatch is reserved. Only Dispatch may result in a provider call.
    pub fn begin(&mut self, turn: &Turn<'_>, guard: &Pipeline) -> Result<Attempt, Error> {
        let (binding, input) = turn.identity(self.history.bytes)?;
        if self.binding.is_some_and(|old| old != binding) {
            return Err(Error::Conflict);
        }
        let id = Sha256::digest(turn.id.as_bytes()).into();
        if let Some(prior) = self.receipts.get(&id) {
            return if prior.input == input {
                Ok(Attempt::Replay(prior.last))
            } else {
                Err(Error::Conflict)
            };
        }
        if self.receipts.len() >= self.capacity {
            return Err(Error::Limit);
        }
        let payload = turn.payload()?;
        let (request, tokens) = self.history.prepare(
            turn.expected,
            turn.instructions,
            turn.question,
            &payload,
            guard,
            Some(&turn.budget),
        )?;
        let started = Event {
            run: request.run,
            sequence: 1,
            phase: Phase::Started,
            input_tokens: tokens.ok_or(Error::Limit)?,
            reported: None,
        };
        self.binding = Some(binding);
        self.receipts.insert(
            id,
            Receipt {
                input,
                last: started,
            },
        );
        let stop = Stop(Arc::new(AtomicBool::new(false)));
        self.running = Some((id, stop.clone()));
        Ok(Attempt::Dispatch {
            request,
            started,
            stop,
        })
    }

    /// Progress never contains partial provider text.
    pub fn progress(&mut self, run: u64) -> Result<Event, Error> {
        let receipt = self.current(run)?;
        let next = receipt
            .last
            .sequence
            .checked_add(1)
            .filter(|n| *n < u64::MAX)
            .ok_or(Error::Limit)?;
        receipt.last.sequence = next;
        receipt.last.phase = Phase::Progress;
        Ok(receipt.last)
    }

    fn current(&mut self, run: u64) -> Result<&mut Receipt, Error> {
        let (id, _) = self.running.as_ref().ok_or(Error::Stale)?;
        self.receipts
            .get_mut(id)
            .filter(|r| r.last.run == run)
            .ok_or(Error::Stale)
    }

    /// Exactly one terminal event. A locally invalid completion becomes a
    /// refusal. The host must verify the scope again before accepting an answer.
    pub fn finish(&mut self, run: u64, outcome: Outcome) -> Result<Event, Error> {
        self.current(run)?;
        let (id, stop) = self.running.take().ok_or(Error::Stale)?;
        stop.0.store(true, Ordering::Release);
        let (mut phase, answer, reported) = match outcome {
            Outcome::Completed(reply) => (Phase::Completed, Some(reply.text), reply.usage),
            Outcome::Failed => (Phase::Failed, None, None),
            Outcome::Refused => (Phase::Refused, None, None),
            Outcome::Cancelled => (Phase::Cancelled, None, None),
        };
        if self.history.finish(run, answer).is_err() {
            phase = Phase::Refused;
        }
        let receipt = self.receipts.get_mut(&id).ok_or(Error::Stale)?;
        receipt.last.sequence += 1;
        receipt.last.phase = phase;
        receipt.last.reported = reported;
        Ok(receipt.last)
    }
}

impl Turn<'_> {
    /// Resolve a one-based citation against this exact authorized selection.
    /// The host must still check access before opening it.
    pub fn citation(&self, ordinal: usize) -> Option<&Evidence<'_>> {
        self.evidence.get(ordinal.checked_sub(1)?)
    }

    fn payload(&self) -> Result<String, Error> {
        if self.evidence.is_empty() {
            return Ok(self.question.into());
        }
        let sources: Vec<_> = self
            .evidence
            .iter()
            .enumerate()
            .map(|(i, e)| serde_json::json!({"citation":i+1,"text":e.text}))
            .collect();
        serde_json::to_string(&serde_json::json!({"evidence":sources,"question":self.question}))
            .map_err(|_| Error::Limit)
    }

    fn identity(&self, bytes: usize) -> Result<(Key, Key), Error> {
        let mut binding = Sha256::new();
        for value in [self.scope, self.budget.model, self.id] {
            if value.trim().is_empty() {
                return Err(Error::Denied);
            }
        }
        let field = |hash: &mut Sha256, s: &str| {
            hash.update(s.len().to_le_bytes());
            hash.update(s.as_bytes());
        };
        field(&mut binding, self.scope);
        field(&mut binding, self.budget.model);
        let mut remaining = bytes
            .checked_sub(self.instructions.len())
            .and_then(|n| n.checked_sub(self.question.len()))
            .ok_or(Error::Limit)?;
        let mut seen = BTreeSet::new();
        for e in self.evidence {
            remaining = remaining.checked_sub(e.text.len()).ok_or(Error::Limit)?;
            if !seen.insert((e.source, e.revision, e.locator)) {
                return Err(Error::Conflict);
            }
            for value in [e.source, e.revision, e.locator, e.text] {
                if value.trim().is_empty() {
                    return Err(Error::Denied);
                }
                field(&mut binding, value);
            }
        }
        let binding: Key = binding.finalize().into();
        let mut input = Sha256::new();
        input.update(binding);
        input.update(self.expected.to_le_bytes());
        field(&mut input, self.options);
        field(&mut input, self.instructions);
        field(&mut input, self.question);
        input.update(self.budget.context.to_le_bytes());
        input.update(self.budget.reserve_output.to_le_bytes());
        Ok((binding, input.finalize().into()))
    }
}
