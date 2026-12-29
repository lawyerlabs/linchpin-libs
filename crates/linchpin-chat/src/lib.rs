//! The host authorizes each request, verifies replies and owns expiry.
//! Use Session for scoped retries and evidence, Conversation for plain text.
//! This crate holds completed exchanges only. Serialize changes per conversation.
#![forbid(unsafe_code)]

mod session;
#[cfg(feature = "tokenizers")]
mod tokenizer;
pub use session::*;
#[cfg(feature = "tokenizers")]
pub use tokenizer::LocalTokenizer;

use linchpin_guard::{Decision, FailMode, GuardRequest, Message as GuardMessage, Pipeline, Role};
use linchpin_llm::Message;
use std::collections::VecDeque;

#[derive(PartialEq, Eq, Debug)]
pub enum Error {
    Busy,
    Conflict,
    Stale,
    Limit,
    Denied,
}

pub struct Exchange {
    pub question: String,
    pub answer: String,
}

pub struct Request {
    pub run: u64,
    pub messages: Vec<Message>,
    /// Complete exchanges omitted from this model request, including evicted ones.
    pub omitted: u64,
}

pub struct Conversation {
    revision: u64,
    serial: u64,
    active: Option<(u64, String)>,
    turns: VecDeque<Exchange>,
    max_turns: usize,
    bytes: usize,
}

impl Conversation {
    /// Both retained text and each request are limited in UTF-8 bytes.
    pub fn new(max_turns: usize, bytes: usize) -> Self {
        Self {
            revision: 0,
            serial: 0,
            active: None,
            turns: VecDeque::new(),
            max_turns,
            bytes,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn turns(&self) -> impl DoubleEndedIterator<Item = &Exchange> {
        self.turns.iter()
    }

    /// Plain text only. Never put source text in the trusted prefix.
    pub fn start(
        &mut self,
        expected: u64,
        prefix: &str,
        question: &str,
        guard: &Pipeline,
    ) -> Result<Request, Error> {
        self.prepare(expected, prefix, question, question, guard, None)
            .map(|(request, _)| request)
    }

    fn prepare(
        &mut self,
        expected: u64,
        prefix: &str,
        question: &str,
        payload: &str,
        guard: &Pipeline,
        budget: Option<&TokenBudget<'_>>,
    ) -> Result<(Request, Option<usize>), Error> {
        if expected != self.revision {
            return Err(Error::Conflict);
        }
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        if guard.fail_mode() != FailMode::FailClosed {
            return Err(Error::Denied);
        }
        if self.max_turns == 0 || question.trim().is_empty() {
            return Err(Error::Limit);
        }
        let available = self
            .bytes
            .checked_sub(prefix.len())
            .and_then(|n| n.checked_sub(payload.len()))
            .ok_or(Error::Limit)?;
        let mut keep = self.suffix(available);
        let mut messages = vec![GuardMessage::new(Role::System, prefix)];
        for t in self.turns.iter().skip(self.turns.len() - keep) {
            messages.push(GuardMessage::new(Role::User, &t.question));
            messages.push(GuardMessage::new(Role::Assistant, &t.answer));
        }
        messages.push(GuardMessage::new(Role::User, payload));
        // Count the exact candidate including the model's template. Removing
        // complete pairs preserves role order even with non-additive tokenizers.
        let tokens = if let Some(budget) = budget {
            let limit = budget
                .context
                .checked_sub(budget.reserve_output)
                .ok_or(Error::Limit)?;
            loop {
                let count = (budget.count)(budget.model, &messages)
                    .filter(|&n| n > 0)
                    .ok_or(Error::Limit)?;
                if count <= limit {
                    break Some(count);
                }
                if keep == 0 {
                    return Err(Error::Limit);
                }
                messages.drain(1..3);
                keep -= 1;
            }
        } else {
            None
        };
        let (decision, checked) = guard.run(GuardRequest::new("chat", messages.clone()));
        if !matches!(decision, Decision::Allow) || checked.messages != messages {
            return Err(Error::Denied);
        }
        let messages = messages
            .into_iter()
            .map(|m| match m.role {
                Role::System => Ok(Message::System(m.text)),
                Role::User => Ok(Message::User(m.text)),
                Role::Assistant => Ok(Message::Assistant(m.text)),
                Role::Tool => Err(Error::Denied),
            })
            .collect::<Result<_, _>>()?;
        self.serial = self.serial.checked_add(1).ok_or(Error::Limit)?;
        self.active = Some((self.serial, question.into()));
        Ok((
            Request {
                run: self.serial,
                messages,
                omitted: self.revision - keep as u64,
            },
            tokens,
        ))
    }

    fn suffix(&self, mut budget: usize) -> usize {
        self.turns
            .iter()
            .rev()
            .take_while(|turn| {
                let Some(left) = budget.checked_sub(turn.question.len() + turn.answer.len()) else {
                    return false;
                };
                budget = left;
                true
            })
            .count()
    }

    /// Pass None for cancellation, failed validation or provider failure.
    /// A late completion cannot finalize a newer run.
    pub fn finish(&mut self, run: u64, answer: Option<String>) -> Result<(), Error> {
        if self.active.as_ref().map(|(id, _)| *id) != Some(run) {
            return Err(Error::Stale);
        }
        let (_, question) = self.active.take().ok_or(Error::Stale)?;
        let Some(answer) = answer else { return Ok(()) };
        let available = self
            .bytes
            .checked_sub(question.len())
            .and_then(|n| n.checked_sub(answer.len()))
            .ok_or(Error::Limit)?;
        if answer.trim().is_empty() {
            return Err(Error::Denied);
        }
        let keep = self.suffix(available).min(self.max_turns.saturating_sub(1));
        self.turns.drain(..self.turns.len() - keep);
        self.turns.push_back(Exchange { question, answer });
        self.revision += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_does_not_advance_or_complete_a_new_request() {
        let mut c = Conversation::new(2, 30);
        let guard = Pipeline::default();
        let a = c.start(0, "x", "first", &guard).unwrap();
        assert!(matches!(c.start(0, "x", "other", &guard), Err(Error::Busy)));
        c.finish(a.run, None).unwrap();
        let b = c.start(0, "x", "second", &guard).unwrap();
        assert_eq!(c.finish(a.run, Some("late".into())), Err(Error::Stale));
        c.finish(b.run, Some("reply".into())).unwrap();
        assert!(matches!(
            c.start(0, "x", "old", &guard),
            Err(Error::Conflict)
        ));
        let next = c.start(1, "x", "next", &guard).unwrap();
        assert_eq!(
            next.messages,
            [
                Message::System("x".into()),
                Message::User("second".into()),
                Message::Assistant("reply".into()),
                Message::User("next".into())
            ]
        );
        c.finish(next.run, None).unwrap();
        let trimmed = c.start(1, "x", "12345678901234567890", &guard).unwrap();
        assert_eq!((trimmed.omitted, trimmed.messages.len()), (1, 2));
        assert_eq!(
            c.finish(trimmed.run, Some("a".repeat(11))),
            Err(Error::Limit)
        );
        assert_eq!(c.revision(), 1);
    }
    #[test]
    fn guard_checks_all_roles_and_size_is_in_bytes() {
        let mut c = Conversation::new(1, 8);
        let guard = Pipeline::builder().max_len(4).build();
        assert!(matches!(c.start(0, "a", "éééé", &guard), Err(Error::Limit)));
        let id = c.start(0, "a", "b", &guard).unwrap().run;
        c.finish(id, Some("abc".into())).unwrap();
        assert!(matches!(c.start(1, "a", "c", &guard), Err(Error::Denied)));
        let id = c.start(1, "a", "c", &Pipeline::default()).unwrap().run;
        c.finish(id, Some("d".into())).unwrap();
        assert_eq!(c.turns().count(), 1);
    }
}
