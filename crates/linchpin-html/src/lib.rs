//! Unstyled HTML fragments. Hosts supply styles, forms and actions.
#![forbid(unsafe_code)]

pub mod conversation;

/// Escape plain text for HTML text or a quoted attribute value.
pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
}
