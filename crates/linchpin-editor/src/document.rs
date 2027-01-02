//! A saved document. It is cleaned once, when it is made.

use crate::plain::to_plain_text;
use crate::sanitize::{sanitize_html, spaced_text, to_email_html};
use linchpin_html::html_escape;

/// The HTML is nested more than about 200 levels, or makes more than 20,000
/// elements. Cleaning it could take too much time and memory. No part of it
/// is kept, because a guess at its text could show hidden content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooComplex;

impl std::fmt::Display for TooComplex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the HTML is too complex")
    }
}
impl std::error::Error for TooComplex {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorDocument {
    saved_html: String,
}

impl EditorDocument {
    /// Clean untrusted HTML.
    pub fn new(untrusted_html: &str) -> Result<Self, TooComplex> {
        let saved_html = sanitize_html(untrusted_html).ok_or(TooComplex)?;
        Ok(Self { saved_html })
    }

    /// One paragraph for each line. `plain_text` gives the same lines back.
    pub fn from_plain_text(text: &str) -> Result<Self, TooComplex> {
        if text.is_empty() {
            return Ok(Self::default());
        }
        let html: String = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').replace(['\r', '\0'], " "))
            .map(|line| format!("<p>{}</p>", spaced_text(&html_escape(&line), true)))
            .collect();
        Self::new(&html)
    }

    /// Read a submitted form. The browser sends the rich field when the
    /// script runs and the plain field when it does not, never both.
    pub fn from_form(
        rich_html: Option<&str>,
        plain_text: Option<&str>,
    ) -> Result<Self, TooComplex> {
        match rich_html {
            Some(html) => Self::new(html),
            None => Self::from_plain_text(plain_text.unwrap_or_default()),
        }
    }

    /// Safe to save, and to show in an element with the class `lp-content`.
    pub fn saved_html(&self) -> &str {
        &self.saved_html
    }
    /// Inline styles and no classes.
    pub fn email_html(&self) -> String {
        to_email_html(&self.saved_html)
    }
    /// One line for each block, and a tab between table cells.
    pub fn plain_text(&self) -> String {
        to_plain_text(&self.saved_html)
    }

    /// The saved HTML with each match of `phrase` in
    /// `<mark class="lp-mark">`, for display only. A match must be inside
    /// one run of text. ASCII letter case is ignored. Saved and sent
    /// content does not change, and cleaning removes the marks.
    pub fn marked_html(&self, phrase: &str) -> String {
        if phrase.is_empty() {
            return self.saved_html.clone();
        }
        // Saved HTML escapes `<` and `>` in text and attributes, so these
        // characters occur only around tags.
        let mut out = String::with_capacity(self.saved_html.len());
        for part in self.saved_html.split_inclusive('>') {
            let (text, tag) = part.split_at(part.find('<').unwrap_or(part.len()));
            out.push_str(&mark_text(text, phrase));
            out.push_str(tag);
        }
        out
    }
}

fn mark_text(escaped: &str, phrase: &str) -> String {
    // The reverse of `html_escape`, with `&amp;` last.
    let text = escaped
        .replace("&#39;", "'")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    let (lower, wanted) = (text.to_ascii_lowercase(), phrase.to_ascii_lowercase());
    let mut out = String::new();
    let mut start = 0;
    for (at, found) in lower.match_indices(&wanted) {
        out.push_str(&html_escape(&text[start..at]));
        start = at + found.len();
        out.push_str(&format!(
            "<mark class=\"lp-mark\">{}</mark>",
            html_escape(&text[at..start])
        ));
    }
    out + &html_escape(&text[start..])
}
