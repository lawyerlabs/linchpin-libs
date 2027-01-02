//! Cleans untrusted HTML against the fixed list.
//!
//! An HTML5 parser reads the input. Only known tags, a few checked
//! attributes and the allowlist classes are written again. Text is never
//! removed, except the content of script, style and similar elements.

use crate::allowlist::{GROUPS, Group, digits, is_safe_url};
use crate::dom::{Attrs, Data, Dom};
use linchpin_html::html_escape;

/// Elements nested deeper than this lose their tags, not their text.
const MAX_DEPTH: usize = 48;

/// Dropped with their content. SVG and MathML are dropped too.
const DROPPED: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "template", "textarea", "select", "title",
    "xmp", "noembed", "noframes", "noscript",
];

/// Output tags that do not start a new line.
const INLINE: &[&str] = &["span", "strong", "em", "u", "s", "a"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    /// Classes from the allowlist, no `style`.
    Saved,
    /// Inline styles, no classes.
    Email,
}

/// Class-only HTML that is safe to save and to show under
/// `style-src 'self'`. Cleaning the result again does not change it.
/// `None` means that the input is too complex.
pub(crate) fn sanitize_html(input: &str) -> Option<String> {
    // Removing a tag can change how the rest nests. The second pass writes
    // the form that a browser would read back.
    let first = serialize(&Dom::parse_untrusted(input)?, Output::Saved);
    // One element can become more than one, so the limit applies again. A
    // document that was accepted can then always be opened again.
    Some(serialize(&Dom::parse_untrusted(&first)?, Output::Saved))
}

/// Email HTML with inline styles and no classes, from saved HTML.
pub(crate) fn to_email_html(saved: &str) -> String {
    format!(
        "<div style=\"font-family:Arial, sans-serif;font-size:14px;color:#1c2833\">{}</div>",
        serialize(&Dom::parse(saved), Output::Email)
    )
}

fn serialize(dom: &Dom, output: Output) -> String {
    enum Step {
        /// A node, and whether its spaces and line breaks count.
        Node(usize, bool),
        Close(&'static str),
    }
    let mut out = String::new();
    let mut depth = 0;
    // A single space here would disappear: at the start of a line, or after
    // another space.
    let mut space_is_lost = true;
    let mut steps: Vec<Step> = dom
        .top()
        .iter()
        .rev()
        .map(|&id| Step::Node(id, false))
        .collect();
    while let Some(step) = steps.pop() {
        let (id, spaced) = match step {
            Step::Node(id, spaced) => (id, spaced),
            Step::Close(tag) => {
                depth -= 1;
                out.push_str(&format!("</{tag}>"));
                space_is_lost |= !INLINE.contains(&tag);
                continue;
            }
        };
        let node = dom.node(id);
        let attrs = match &node.data {
            Data::Text(text) => {
                let text = html_escape(text);
                let text = if spaced {
                    spaced_text(&text, space_is_lost)
                } else {
                    text
                };
                if !text.is_empty() {
                    space_is_lost = text.ends_with(' ') || text.ends_with("<br>");
                }
                out.push_str(&text);
                continue;
            }
            Data::Element { attrs, .. } => attrs,
            Data::Other => continue,
        };
        let Some(source) = node.tag().filter(|tag| !DROPPED.contains(tag)) else {
            continue;
        };
        if source == "br" {
            out.push_str("<br>");
            space_is_lost = true;
            continue;
        }
        if depth < MAX_DEPTH {
            for tag in output_tags(source, attrs) {
                out.push_str(&open_tag(tag, source, attrs, output));
                steps.push(Step::Close(tag));
                depth += 1;
                space_is_lost |= !INLINE.contains(&tag);
            }
            // An empty paragraph has no height in email clients.
            if output == Output::Email && source == "p" && node.children.is_empty() {
                out.push_str("<br>");
            }
        }
        let spaced = match style(attrs, "white-space").as_str() {
            "pre" | "pre-wrap" | "break-spaces" => true,
            "" => spaced || source == "pre",
            _ => false,
        };
        steps.extend(node.children.iter().rev().map(|&id| Step::Node(id, spaced)));
    }
    out
}

/// Line breaks become `<br>` and repeated spaces become no-break spaces, so
/// that preformatted text keeps its rows and columns in a paragraph.
pub(crate) fn spaced_text(escaped: &str, space_is_lost: bool) -> String {
    escaped
        .replace('\t', "    ")
        .split('\n')
        .enumerate()
        .map(|(row, line)| {
            let mut line = line.replace("  ", "\u{a0}\u{a0}");
            if (row > 0 || space_is_lost) && line.starts_with(' ') {
                line.replace_range(..1, "\u{a0}");
            }
            line
        })
        .collect::<Vec<_>>()
        .join("<br>")
}

/// The last value of a style property, or an empty string.
fn style(attrs: &Attrs, property: &str) -> String {
    declarations(attrs)
        .filter(|(key, _)| key == property)
        .map(|(_, value)| value)
        .last()
        .unwrap_or_default()
}

/// The tags to write for a source element, from outer to inner. An unknown
/// inline element gives none. An unknown block becomes `div`, so that its
/// text does not join the text beside it.
fn output_tags(tag: &str, attrs: &Attrs) -> Vec<&'static str> {
    let style = |property| style(attrs, property);
    vec![match tag {
        // Google Docs puts a whole copy in <b style="font-weight:normal">.
        "b" | "strong" if matches!(style("font-weight").as_str(), "normal" | "400") => {
            return Vec::new();
        }
        "b" | "strong" => "strong",
        "i" | "em" => "em",
        "u" | "ins" => "u",
        "s" | "strike" | "del" => "s",
        "span" => {
            // Google Docs writes bold, italic and lines as styles.
            let mut tags = vec!["span"];
            let weight = style("font-weight");
            if weight == "bold" || digits(&weight).is_some_and(|w| w >= 600) {
                tags.push("strong");
            }
            if style("font-style") == "italic" {
                tags.push("em");
            }
            let line = style("text-decoration") + &style("text-decoration-line");
            if line.contains("underline") {
                tags.push("u");
            }
            if line.contains("line-through") {
                tags.push("s");
            }
            return tags;
        }
        "a" => "a",
        "p" => "p",
        "h1" => "h1",
        "h2" => "h2",
        "h3" | "h4" | "h5" | "h6" => "h3",
        "ul" => "ul",
        "ol" => "ol",
        "li" => "li",
        "blockquote" => "blockquote",
        "table" => "table",
        "thead" => "thead",
        "tbody" => "tbody",
        "tfoot" => "tfoot",
        "tr" => "tr",
        "th" => "th",
        "td" => "td",
        "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "nav"
        | "address" | "figure" | "figcaption" | "center" | "pre" | "dl" | "dt" | "dd"
        | "fieldset" | "form" | "details" | "summary" => "div",
        _ => return Vec::new(),
    }]
}

fn open_tag(tag: &str, source: &str, attrs: &Attrs, output: Output) -> String {
    let mut out = format!("<{tag}");
    // A style on a span belongs to the span, not to the <strong> inside it.
    if source == "span" && tag != "span" {
        return out + ">";
    }
    match tag {
        "a" => {
            if let Some(href) = attrs.get("href").filter(|href| is_safe_url(href)) {
                out.push_str(&format!(" href=\"{}\"", html_escape(href.trim())));
            }
        }
        "ol" => push_number(&mut out, attrs, "start", 2, 9999),
        "td" | "th" => {
            push_number(&mut out, attrs, "colspan", 2, 100);
            push_number(&mut out, attrs, "rowspan", 2, 100);
        }
        _ => {}
    }
    // The role class and its email style come from the tag, never from input.
    let (role_class, role_style) = match tag {
        "table" => ("lp-table", "border-collapse:collapse"),
        "th" => (
            "lp-th",
            "border:1px solid #c5ccd6;padding:6px 8px;background-color:#eef2f6;text-align:left",
        ),
        "td" => ("lp-td", "border:1px solid #c5ccd6;padding:6px 8px"),
        "p" => ("", "margin:0 0 8px"),
        _ => ("", ""),
    };
    let choices = GROUPS
        .iter()
        .filter(|group| group.tags.contains(&tag))
        .filter_map(|group| Some((group, chosen(group, attrs)?)));
    let (name, separator, mut values) = match output {
        Output::Saved => ("class", " ", vec![role_class.to_string()]),
        Output::Email => ("style", ";", vec![role_style.to_string()]),
    };
    values.extend(choices.map(|(group, choice)| match output {
        Output::Saved => choice.class.to_string(),
        Output::Email => format!("{}:{}", group.property, choice.css),
    }));
    values.retain(|value| !value.is_empty());
    if !values.is_empty() {
        out.push_str(&format!(
            " {name}=\"{}\"",
            html_escape(&values.join(separator))
        ));
    }
    out + ">"
}

/// The value of one group: first a class, then an inline style, then the
/// old `align` attribute that Excel writes.
fn chosen(group: &Group, attrs: &Attrs) -> Option<&'static crate::allowlist::Choice> {
    attrs
        .get("class")
        .unwrap_or_default()
        .split_ascii_whitespace()
        .find_map(|class| group.choices.iter().find(|c| c.class == class))
        .or_else(|| {
            declarations(attrs)
                .filter(|(key, _)| {
                    key == group.property
                        || (key == "background" && group.property == "background-color")
                })
                .find_map(|(_, value)| group.match_style(&value))
        })
        .or_else(|| {
            attrs
                .get("align")
                .filter(|_| group.property == "text-align")
                .and_then(|value| group.match_style(value))
        })
}

fn declarations(attrs: &Attrs) -> impl Iterator<Item = (String, String)> {
    attrs
        .get("style")
        .unwrap_or_default()
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(key, value)| {
            (
                key.trim().to_ascii_lowercase(),
                value.trim().to_ascii_lowercase(),
            )
        })
}

fn push_number(out: &mut String, attrs: &Attrs, name: &str, min: u32, max: u32) {
    if let Some(value) = attrs.get(name)
        && let Some(number) = digits(value)
        && (min..=max).contains(&number)
    {
        out.push_str(&format!(" {name}=\"{number}\""));
    }
}
