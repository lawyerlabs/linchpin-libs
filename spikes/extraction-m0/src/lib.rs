//! M0 spike for structured extraction (lawyerlabs/linchpin-libs#32).
//!
//! A synthetic invoice corpus, an evidence check and a scorer. This is a
//! measurement tool, not the extraction crate.
#![forbid(unsafe_code)]

pub mod corpus;
pub mod evidence;
pub mod journal;
pub mod layout;
pub mod prompt;
pub mod run;
pub mod schema;
pub mod score;
