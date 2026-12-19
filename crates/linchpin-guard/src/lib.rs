//! Fail-closed guard pipeline for Linchpin AI requests.
//!
//! A [`Pipeline`] runs an ordered list of [`Stage`]s over a request before
//! any model call. Stages may pass the request through, rewrite it (for
//! example, replace sensitive spans with placeholders), or refuse it.
//!
//! The pipeline is deliberately synchronous and I/O-free: it has no model
//! client, no network access and no persistence. Firm policy — which
//! stages are enabled, what counts as sensitive, and where placeholder
//! mappings are kept — belongs to the consuming app or `ee/` service, not
//! to this crate.
//!
//! Safety invariant: a stage error fails **closed**. [`FailMode::FailClosed`]
//! is the default; a stage that cannot decide refuses the request rather
//! than letting it through unexamined.

pub mod decision;
pub mod error;
pub mod pipeline;
pub mod request;

pub use decision::{BlockCode, Decision};
pub use error::GuardError;
pub use pipeline::{FailMode, Pipeline, PipelineBuilder, Stage, StageOutcome};
pub use request::{GuardRequest, Message, Role};
