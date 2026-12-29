//! Server-rendered components from the Linchpin staff design catalogue.
//!
//! Consumers serve the staff shell stylesheet and scripts. Parameters documented
//! as HTML must come from trusted renderers or be escaped with [`html_escape`].

#![forbid(unsafe_code)]

pub use linchpin_html::html_escape;

/// Staff defaults for the question form.
pub mod conversation {
    pub use linchpin_html::conversation::utterance;

    pub fn composer(label: &str, draft: &str, limit: usize) -> String {
        linchpin_html::conversation::composer("question", label, draft, limit, 3)
    }
}

mod icons;
mod ui;

pub use icons::{Icon, Tone, counted_heading, icon, state_html};
pub use ui::{
    Button, Column, Editor, Message, action_label, edit_table, empty, field, mixed_table, table,
};
