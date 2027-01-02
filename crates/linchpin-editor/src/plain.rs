//! The plain text copy of a document.

use crate::dom::{Data, Dom};

/// One line for each block, `- ` or `1. ` for list items, and a tab between
/// table cells. A link keeps its address in brackets when the text does not
/// show it. As in a browser or an email, a `<br>` at the very end of a block
/// does not show an extra line. Saved HTML has a limited depth.
pub(crate) fn to_plain_text(saved: &str) -> String {
    let dom = Dom::parse(saved);
    let mut out = String::new();
    write(&dom, dom.top(), &mut out);
    without_last_break(&out).to_string()
}

/// The end of a block is one line break. Others were written by the author.
fn without_last_break(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

fn write(dom: &Dom, nodes: &[usize], out: &mut String) {
    for &id in nodes {
        let node = dom.node(id);
        let (tag, attrs) = match &node.data {
            Data::Text(text) => {
                write_text(text, out);
                continue;
            }
            Data::Element { attrs, .. } => (node.tag().unwrap_or_default(), attrs),
            Data::Other => continue,
        };
        let inner = || {
            let mut inner = String::new();
            write(dom, &node.children, &mut inner);
            inner
        };
        match tag {
            "br" => out.push('\n'),
            "p" | "div" | "h1" | "h2" | "h3" | "blockquote" => {
                start_line(out);
                let text = inner();
                out.push_str(without_last_break(&text));
                out.push('\n');
            }
            "ul" | "ol" => {
                start_line(out);
                let mut number = attrs
                    .get("start")
                    .and_then(|start| start.parse().ok())
                    .unwrap_or(1_u32);
                for &item in &node.children {
                    if dom.node(item).tag() != Some("li") {
                        write(dom, &[item], out);
                        continue;
                    }
                    let mut text = String::new();
                    write(dom, &dom.node(item).children, &mut text);
                    let marker = if tag == "ol" {
                        format!("{number}. ")
                    } else {
                        "- ".to_string()
                    };
                    number += 1;
                    out.push_str(&marker);
                    out.push_str(&without_last_break(&text).replace('\n', "\n  "));
                    out.push('\n');
                }
            }
            "table" => {
                start_line(out);
                write(dom, &node.children, out);
            }
            "tr" => {
                let cells: Vec<String> = node
                    .children
                    .iter()
                    .filter(|&&cell| matches!(dom.node(cell).tag(), Some("td" | "th")))
                    .map(|&cell| {
                        let mut text = String::new();
                        write(dom, &dom.node(cell).children, &mut text);
                        without_last_break(&text).replace('\n', " / ")
                    })
                    .collect();
                out.push_str(&cells.join("\t"));
                out.push('\n');
            }
            "a" => {
                let text = inner();
                out.push_str(&text);
                if let Some(href) = attrs.get("href") {
                    let shown = text.trim();
                    let address = href.trim_start_matches("mailto:");
                    if shown.trim_end_matches('/') != address.trim_end_matches('/') {
                        out.push_str(&format!(" ({address})"));
                    }
                }
            }
            _ => write(dom, &node.children, out),
        }
    }
}

fn start_line(out: &mut String) {
    out.truncate(out.trim_end_matches(' ').len());
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// A line break in HTML source is a space. Other spaces were typed.
fn write_text(text: &str, out: &mut String) {
    let text = text.replace('\u{a0}', " ");
    if !text.contains(['\n', '\r']) {
        out.push_str(&text);
        return;
    }
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let inside_line = !out.is_empty() && !out.ends_with(['\n', ' ']);
    if text.starts_with(char::is_whitespace) && inside_line {
        out.push(' ');
    }
    out.push_str(&words);
    if text.ends_with(char::is_whitespace) && !words.is_empty() {
        out.push(' ');
    }
}
