//! Rich-text editor for server-rendered pages.
//!
//! The crate gives the toolbar HTML, the browser script, and the server
//! functions that clean, mail and copy the text. The host supplies colour
//! tokens, access rules, storage and its own send or save action.
#![forbid(unsafe_code)]

pub mod allowlist;
mod document;
mod dom;
mod plain;
mod render;
mod sanitize;

pub use allowlist::is_safe_url;
pub use document::EditorDocument;
pub use plain::to_plain_text;
pub use render::{Editor, Tools, editor_html};
pub use sanitize::{sanitize_html, to_email_html};

/// The browser script (Tiptap 3.35.4, MIT). The host serves it from its own
/// origin and loads it with `<script src="..." defer>`.
pub const EDITOR_JS: &str = include_str!("../assets/editor.js");
/// The stylesheet, for light and dark pages. The host serves it from its own
/// origin. It also styles saved HTML inside an `lp-content` element.
pub const EDITOR_CSS: &str = include_str!("../assets/editor.css");
/// Licences of the packages in [`EDITOR_JS`]. Ship them with the script.
pub const EDITOR_JS_LICENCES: &str = include_str!("../assets/THIRD-PARTY-NOTICES.txt");

/// Compiles the README example.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
