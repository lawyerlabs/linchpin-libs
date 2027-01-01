//! The fixed list of formatting. Saved HTML carries only these classes.
//! `assets/editor-src/allowlist.json` is the same list for the browser; a
//! test compares the two.

/// One allowed value. `class` is saved, `css` is used in email.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Choice {
    pub class: &'static str,
    pub label: &'static str,
    pub css: &'static str,
}

const fn choice(class: &'static str, label: &'static str, css: &'static str) -> Choice {
    Choice { class, label, css }
}

/// The first font and the 14 px size are the defaults of the page and email.
pub const FONTS: &[Choice] = &[
    choice("lp-font-arial", "Arial", "Arial, sans-serif"),
    choice("lp-font-georgia", "Georgia", "Georgia, serif"),
    choice("lp-font-verdana", "Verdana", "Verdana, sans-serif"),
    choice("lp-font-courier", "Courier New", "'Courier New', monospace"),
];
pub const SIZES: &[Choice] = &[
    choice("lp-size-12", "12", "12px"),
    choice("lp-size-14", "14", "14px"),
    choice("lp-size-16", "16", "16px"),
    choice("lp-size-18", "18", "18px"),
    choice("lp-size-24", "24", "24px"),
];
pub const COLORS: &[Choice] = &[
    choice("lp-color-black", "Black", "#1c2833"),
    choice("lp-color-grey", "Grey", "#5d6673"),
    choice("lp-color-navy", "Navy", "#1a3a5c"),
    choice("lp-color-blue", "Blue", "#0e5a96"),
    choice("lp-color-green", "Green", "#14532d"),
    choice("lp-color-brown", "Brown", "#7a4900"),
    choice("lp-color-red", "Red", "#b3261e"),
    choice("lp-color-purple", "Purple", "#5b3a8e"),
];
pub const HIGHLIGHTS: &[Choice] = &[
    choice("lp-highlight-yellow", "Yellow", "#ffe27a"),
    choice("lp-highlight-green", "Green", "#c8ebcf"),
    choice("lp-highlight-blue", "Blue", "#cfe3f7"),
];
pub const ALIGNMENTS: &[Choice] = &[
    choice("lp-align-left", "Left", "left"),
    choice("lp-align-center", "Centre", "center"),
    choice("lp-align-right", "Right", "right"),
    choice("lp-align-justify", "Justify", "justify"),
];

pub(crate) struct Group {
    pub property: &'static str,
    pub choices: &'static [Choice],
    /// Tags that may carry a class of this group.
    pub tags: &'static [&'static str],
}

pub(crate) const GROUPS: &[Group] = &[
    Group {
        property: "font-family",
        choices: FONTS,
        tags: &["span"],
    },
    Group {
        property: "font-size",
        choices: SIZES,
        tags: &["span"],
    },
    Group {
        property: "color",
        choices: COLORS,
        tags: &["span"],
    },
    Group {
        property: "background-color",
        choices: HIGHLIGHTS,
        tags: &["span"],
    },
    Group {
        property: "text-align",
        choices: ALIGNMENTS,
        tags: &["p", "h1", "h2", "h3", "td", "th"],
    },
];

impl Group {
    /// The allowed choice for an inline style value, if there is one.
    pub fn match_style(&self, value: &str) -> Option<&'static Choice> {
        let wanted = normalize(self.property, value)?;
        self.choices
            .iter()
            .find(|c| normalize(self.property, c.css).as_ref() == Some(&wanted))
    }
}

/// Word, Excel and Google Docs write the same value in different forms:
/// `12pt` or `16px`, `rgb(179, 38, 30)` or `#b3261e`, font lists or names.
fn normalize(property: &str, value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    match property {
        "font-family" => {
            let first = value.split(',').next()?.trim();
            Some(first.trim_matches(['"', '\'']).trim().to_string())
        }
        "font-size" => {
            let (number, hundredths_per_unit) = if let Some(px) = value.strip_suffix("px") {
                (px, 100.0)
            } else {
                (value.strip_suffix("pt")?, 400.0 / 3.0)
            };
            let number = number.trim();
            if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return None;
            }
            let size: f64 = number.parse().ok()?;
            Some(format!("{:.0}", size * hundredths_per_unit))
        }
        "color" | "background-color" => {
            let Some(list) = value
                .strip_prefix("rgb(")
                .and_then(|rest| rest.strip_suffix(')'))
            else {
                return Some(value);
            };
            let parts = list
                .split(',')
                .map(|part| digits(part.trim()).filter(|&n| n <= 255))
                .collect::<Option<Vec<_>>>()?;
            let [r, g, b] = parts[..] else { return None };
            Some(format!("#{r:02x}{g:02x}{b:02x}"))
        }
        _ => Some(value),
    }
}

/// An unsigned number. `str::parse` also takes a plus sign.
pub(crate) fn digits(value: &str) -> Option<u32> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| value.parse().ok())?
}

/// A link is safe only when it is a complete `http://` or `https://`
/// address, or `mailto:` with an address. A short form such as
/// `https:example.test` is refused, because browsers resolve it against the
/// current page. User information (`https://a@b`) is refused, because it
/// hides the real host. The browser script applies the same rule.
pub fn is_safe_url(raw: &str) -> bool {
    let url = raw.trim();
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '\u{feff}'))
    {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        return !host.is_empty()
            && !host.starts_with(':')
            && !host.contains(['@', '\\', '"', '\'']);
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        let address = rest.split('?').next().unwrap_or_default();
        return address
            .split_once('@')
            .is_some_and(|(name, host)| !name.is_empty() && !host.is_empty());
    }
    false
}
