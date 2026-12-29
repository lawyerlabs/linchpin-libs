//! Server-rendered components from the Linchpin staff design catalogue.
//!
//! Consumers serve the staff shell stylesheet and scripts. Parameters documented
//! as HTML must come from trusted renderers or be escaped with [`html_escape`].

#![forbid(unsafe_code)]

pub mod conversation;
mod icons;
mod ui;

pub use icons::{Icon, Tone, counted_heading, icon, state_html};
pub use ui::{
    Button, Column, Editor, Message, action_label, edit_table, empty, field, mixed_table, table,
};

/// Escape plain text for HTML text or a quoted attribute value.
pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
}
