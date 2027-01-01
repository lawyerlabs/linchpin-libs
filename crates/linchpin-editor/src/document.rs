//! A saved document. It is cleaned once, when it is made.

use crate::plain::to_plain_text;
use crate::sanitize::{sanitize_html, to_email_html};
use linchpin_html::html_escape;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorDocument {
    saved_html: String,
}

impl EditorDocument {
    /// Clean untrusted HTML.
    pub fn new(untrusted_html: &str) -> Self {
        Self {
            saved_html: sanitize_html(untrusted_html),
        }
    }

    /// One paragraph for each line. `plain_text` gives the same lines back.
    pub fn from_plain_text(text: &str) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        Self::new(
            &text
                .split('\n')
                .map(|line| line.trim_end_matches('\r'))
                // A no-break space keeps repeated and leading spaces.
                .map(|line| line.replace("  ", "\u{a0}\u{a0}"))
                .map(|line| format!("<p>{}</p>", html_escape(&line)))
                .collect::<String>(),
        )
    }

    /// Read a submitted form. The browser sends the rich field when the
    /// script runs and the plain field when it does not, never both.
    pub fn from_form(rich_html: Option<&str>, plain_text: Option<&str>) -> Self {
        match rich_html {
            Some(html) => Self::new(html),
            None => Self::from_plain_text(plain_text.unwrap_or_default()),
        }
    }

    pub fn saved_html(&self) -> &str {
        &self.saved_html
    }
    pub fn email_html(&self) -> String {
        to_email_html(&self.saved_html)
    }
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
