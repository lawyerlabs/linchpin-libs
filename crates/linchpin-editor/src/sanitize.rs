//! Cleans untrusted HTML against the fixed list.
//!
//! An HTML5 parser reads the input. Only known tags, a few checked
//! attributes and the allowlist classes are written again. Text is never
//! removed, except hidden text and the content of script, style and similar
//! elements.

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
        /// A node, whether its spaces and line breaks count, and whether the
        /// source makes it invisible.
        Node(usize, bool, bool),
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
        .map(|&id| Step::Node(id, false, false))
        .collect();
    while let Some(step) = steps.pop() {
        let (id, spaced, invisible) = match step {
            Step::Node(id, spaced, invisible) => (id, spaced, invisible),
            Step::Close(tag) => {
                depth -= 1;
                out.push_str(&format!("</{tag}>"));
                space_is_lost |= !INLINE.contains(&tag);
                continue;
            }
        };
        let node = dom.node(id);
        let attrs = match &node.data {
            Data::Text(_) if invisible => continue,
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
        if is_removed(attrs) {
            continue;
        }
        let invisible = is_invisible(attrs, invisible);
        if source == "br" {
            if !invisible {
                out.push_str("<br>");
                space_is_lost = true;
            }
            continue;
        }
        if depth < MAX_DEPTH && !invisible {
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
        steps.extend(
            node.children
                .iter()
                .rev()
                .map(|&id| Step::Node(id, spaced, invisible)),
        );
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

/// Values that a browser accepts. It ignores a declaration with another value.
const DISPLAY: &str = "none block inline inline-block flex inline-flex grid inline-grid table inline-table \
    table-row-group table-header-group table-footer-group table-row table-cell table-column-group table-column table-caption \
    list-item contents flow flow-root ruby ruby-text math -webkit-box -webkit-inline-box -webkit-flex -webkit-inline-flex \
    inherit initial unset revert revert-layer";
const VISIBILITY: &str = "visible hidden collapse inherit initial unset revert revert-layer";

/// True when the source shows neither the element nor its content. Its
/// attributes do not stay, so its text would become visible. `mso-hide:all`
/// alone hides text in Outlook only, so that text stays.
fn is_removed(attrs: &Attrs) -> bool {
    attrs.get("hidden").is_some() || winning_style(attrs, "display", DISPLAY) == "none"
}

/// Content takes over `visibility`, and can make itself visible again.
fn is_invisible(attrs: &Attrs, parent: bool) -> bool {
    match winning_style(attrs, "visibility", VISIBILITY).as_str() {
        "hidden" | "collapse" => true,
        "visible" | "initial" => false,
        _ => parent,
    }
}

const OUTER: &str = "block inline";
const INNER: &str = "flow flow-root table flex grid ruby math";

fn is_one_of(word: &str, list: &str) -> bool {
    list.split_ascii_whitespace().any(|known| known == word)
}

/// The value that a browser uses: the last valid one, but `!important` wins.
fn winning_style(attrs: &Attrs, property: &str, valid: &str) -> String {
    let mut winner = (String::new(), false);
    for (_, value) in declarations(attrs).filter(|(key, _)| key == property) {
        let important = value
            .strip_suffix("important")
            .and_then(|rest| rest.trim_end_matches(CSS_SPACE).strip_suffix('!'));
        let value = important.unwrap_or(&value).trim_end_matches(CSS_SPACE);
        let words: Vec<&str> = value.split(CSS_SPACE).filter(|w| !w.is_empty()).collect();
        let known = match words[..] {
            [word] => is_one_of(word, valid),
            // For example `inline flex`, in either order.
            [a, b] if property == "display" => {
                is_one_of(a, OUTER) && is_one_of(b, INNER)
                    || is_one_of(b, OUTER) && is_one_of(a, INNER)
            }
            _ => false,
        };
        if known && (important.is_some() || !winner.1) {
            winner = (value.to_string(), important.is_some());
        }
    }
    winner.0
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

const CSS_SPACE: [char; 5] = [' ', '\t', '\n', '\r', '\u{c}'];

/// The names and values of the `style` attribute, in lower case.
fn declarations(attrs: &Attrs) -> impl Iterator<Item = (String, String)> {
    split_style(attrs.get("style").unwrap_or_default())
        .into_iter()
        .filter_map(|declaration| {
            let (key, value) = declaration.split_once(':')?;
            let clean = |part: &str| part.trim_matches(CSS_SPACE).to_ascii_lowercase();
            Some((clean(key), clean(value)))
        })
}

/// Splits at each `;` that is not in quotes, brackets or an address. A comment
/// is a space.
fn split_style(style: &str) -> Vec<String> {
    let style = style.replace("\r\n", "\n").replace(['\r', '\u{c}'], "\n");
    let mut parts = Vec::new();
    let mut part = String::new();
    // The characters that close the open quote, and the open brackets.
    let mut quote = None;
    let mut closers = Vec::new();
    let mut in_address = false;
    let mut chars = style.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            part.push(c);
            part.extend(chars.next());
            continue;
        }
        if in_address {
            in_address = c != ')';
        } else if quote.is_some() {
            // A line break ends a string that is not complete.
            if quote == Some(c) || c == '\n' {
                quote = None;
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut last = ' ';
            for c in chars.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
            part.push(' ');
            continue;
        } else if c == ';' && closers.is_empty() {
            parts.push(std::mem::take(&mut part));
            continue;
        } else {
            match c {
                '"' | '\'' => quote = Some(c),
                '(' if ends_with_url(&part) => {
                    part.push(c);
                    while let Some(space) = chars.next_if(|c| CSS_SPACE.contains(c)) {
                        part.push(space);
                    }
                    // An address without quotes has no strings or comments.
                    if matches!(chars.peek(), Some('"' | '\'')) {
                        closers.push(')');
                    } else {
                        in_address = true;
                    }
                    continue;
                }
                '(' => closers.push(')'),
                '[' => closers.push(']'),
                '{' => closers.push('}'),
                _ if closers.last() == Some(&c) => {
                    closers.pop();
                }
                _ => {}
            }
        }
        part.push(c);
    }
    parts.push(part);
    parts
}

/// True for the name `url`, and not for `curl`, `#url` or `@url`.
fn ends_with_url(part: &str) -> bool {
    let mut last = part.chars().rev();
    let name = [last.next(), last.next(), last.next()].map(|c| c.map(|c| c.to_ascii_lowercase()));
    name == [Some('l'), Some('r'), Some('u')]
        && !last
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || "-_#@\\".contains(c) || !c.is_ascii())
}

fn push_number(out: &mut String, attrs: &Attrs, name: &str, min: u32, max: u32) {
    if let Some(value) = attrs.get(name)
        && let Some(number) = digits(value)
        && (min..=max).contains(&number)
    {
        out.push_str(&format!(" {name}=\"{number}\""));
    }
}
