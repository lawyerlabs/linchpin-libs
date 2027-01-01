//! Server-rendered toolbar, menus and editor fields. No script, style or
//! colour is written here.

use crate::EditorDocument;
use crate::allowlist::{ALIGNMENTS, COLORS, Choice, FONTS, HIGHLIGHTS, SIZES};
use linchpin_html::html_escape;

/// Which tools an editor offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tools {
    /// All tools. The stylesheet shows as many as the width allows, in one
    /// row. The others are in the More menu.
    All,
    /// Bold, italic, bulleted list and link, for a small panel.
    Basic,
}

/// One editor in a host form.
pub struct Editor<'a> {
    /// Unique in the page.
    pub id: &'a str,
    /// The accessible name of the text, for example "Message".
    pub label: &'a str,
    /// Form field for the plain text, sent when the script does not run.
    pub plain_field: &'a str,
    /// Form field for the HTML, sent when the script runs. Read both with
    /// [`EditorDocument::from_form`].
    pub rich_field: &'a str,
    pub document: &'a EditorDocument,
    pub tools: Tools,
}

/// The smallest width of the toolbar that shows a tool in the row.
/// The stylesheet has the sizes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    Any,
    Small,
    Phone,
    Side,
    Full,
}

impl From {
    fn name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Small => "small",
            Self::Phone => "phone",
            Self::Side => "side",
            Self::Full => "full",
        }
    }
}

enum Does {
    /// Run an action and show whether it is on.
    Toggle,
    Run,
    Menu,
}

struct Tool {
    name: &'static str,
    label: &'static str,
    keys: &'static str,
    icon: &'static str,
    from: From,
    does: Does,
    basic: bool,
}

const fn tool(
    name: &'static str,
    label: &'static str,
    keys: &'static str,
    from: From,
    does: Does,
    icon: &'static str,
) -> Tool {
    Tool {
        name,
        label,
        keys,
        icon,
        from,
        does,
        basic: false,
    }
}
const fn basic(tool: Tool) -> Tool {
    Tool {
        basic: true,
        ..tool
    }
}

/// Groups in keyboard order. A thin line separates the groups.
const TOOLS: &[&[Tool]] = &[
    &[
        tool(
            "font",
            "Font",
            "",
            From::Side,
            Does::Menu,
            "M6 19l6-14 6 14M8.2 14h7.6",
        ),
        tool(
            "size",
            "Size",
            "",
            From::Side,
            Does::Menu,
            "M3 19l4.5-11L12 19M4.6 15h5.8M14 19l3-7 3 7M15 17h4",
        ),
    ],
    &[
        basic(tool(
            "bold",
            "Bold",
            "Ctrl+B",
            From::Any,
            Does::Toggle,
            "M7 5h6a3.5 3.5 0 0 1 0 7H7zM7 12h7a3.5 3.5 0 0 1 0 7H7z",
        )),
        basic(tool(
            "italic",
            "Italic",
            "Ctrl+I",
            From::Any,
            Does::Toggle,
            "M10 5h8M6 19h8M14 5l-4 14",
        )),
        tool(
            "underline",
            "Underline",
            "Ctrl+U",
            From::Side,
            Does::Toggle,
            "M7 4v7a5 5 0 0 0 10 0V4M5 20h14",
        ),
        tool(
            "strike",
            "Strikethrough",
            "Ctrl+Shift+S",
            From::Full,
            Does::Toggle,
            "M4 12h16M16.5 7.5C16 5.8 14.3 5 12 5 9.5 5 7.5 6.2 7.5 8.500M7.5 16c.5 2 2.3 3 4.5 3 2.6 0 4.5-1.3 4.5-3.5",
        ),
    ],
    &[
        tool(
            "color",
            "Text colour",
            "",
            From::Small,
            Does::Menu,
            "M7.5 15L12 4l4.5 11M9 11.500h6",
        ),
        tool(
            "highlight",
            "Highlight",
            "",
            From::Full,
            Does::Menu,
            "M9 11l6-7 4 3.5-6 7zM9 11l-1.5 3.500L10 16l3-1.5",
        ),
    ],
    &[
        basic(tool(
            "bullets",
            "Bulleted list",
            "Ctrl+Shift+8",
            From::Any,
            Does::Toggle,
            "M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01",
        )),
        tool(
            "numbers",
            "Numbered list",
            "Ctrl+Shift+7",
            From::Full,
            Does::Toggle,
            "M10 6h10M10 12h10M10 18h10M4 4.500L5.5 4v4M4 14.500c0-1.5 2.5-1.5 2.5 0 0 1-2.5 2-2.5 3.500h2.5",
        ),
        tool(
            "align",
            "Alignment",
            "",
            From::Full,
            Does::Menu,
            "M4 6h16M4 12h10M4 18h13",
        ),
    ],
    &[
        basic(tool(
            "link",
            "Link",
            "",
            From::Any,
            Does::Menu,
            "M10 14a4.5 4.5 0 0 0 6.4 0l3-3A4.5 4.5 0 0 0 13 4.600l-1.2 1.200M14 10a4.5 4.5 0 0 0-6.4 0l-3 3A4.5 4.5 0 0 0 11 19.400l1.2-1.2",
        )),
        tool(
            "table",
            "Table",
            "",
            From::Phone,
            Does::Menu,
            "M4 5h16v14H4zM4 10h16M4 14.500h16M10 5v14",
        ),
    ],
    &[
        tool(
            "undo",
            "Undo",
            "Ctrl+Z",
            From::Full,
            Does::Run,
            "M8 5L4 9l4 4M4 9h10a5.5 5.5 0 0 1 0 11h-3",
        ),
        tool(
            "redo",
            "Redo",
            "Ctrl+Shift+Z",
            From::Full,
            Does::Run,
            "M16 5l4 4-4 4M20 9H10a5.5 5.5 0 0 0 0 11h3",
        ),
        tool(
            "clear",
            "Clear formatting",
            "",
            From::Full,
            Does::Run,
            "M9 19l-5-5L14 4l6 6-9 9zM9 9l6 6M11 19h9",
        ),
    ],
];
const MORE: Tool = tool(
    "more",
    "More tools",
    "",
    From::Any,
    Does::Menu,
    "M5 12h.01M12 12h.01M19 12h.01",
);

/// The editor for a host form. Without the script it is a plain text box.
pub fn editor_html(editor: &Editor<'_>) -> String {
    let id = html_escape(editor.id);
    let all = editor.tools == Tools::All;
    let groups: Vec<Vec<&Tool>> = TOOLS
        .iter()
        .map(|group| group.iter().filter(|t| all || t.basic).collect())
        .filter(|group: &Vec<&Tool>| !group.is_empty())
        .collect();
    let row = groups
        .iter()
        .map(|group| group.iter().map(|t| row_button(t, &id)).collect::<String>())
        .collect::<Vec<_>>()
        .join("<span class=\"lp-editor-line\" aria-hidden=\"true\"></span>");
    let more = if all {
        row_button(&MORE, &id)
    } else {
        String::new()
    };
    let menus: String = if all {
        [
            choice_menu(&id, "font", "Font", FONTS, false),
            choice_menu(&id, "size", "Size", SIZES, false),
            choice_menu(&id, "color", "Text colour", COLORS, false),
            choice_menu(&id, "highlight", "Highlight", HIGHLIGHTS, true),
            choice_menu(&id, "align", "Alignment", ALIGNMENTS, false),
            table_menu(&id),
            link_menu(&id),
            more_menu(&id),
        ]
        .concat()
    } else {
        link_menu(&id)
    };
    format!(
        "<div class=\"lp-editor\" data-lp-editor id=\"{id}\">\
         <div class=\"lp-editor-bar\" hidden>\
         <div class=\"lp-editor-toolbar\" role=\"toolbar\" aria-label=\"Formatting\">{row}{more}</div>{menus}</div>\
         <p class=\"lp-editor-note\" role=\"status\"></p>\
         <div class=\"lp-editor-page lp-content\" hidden></div>\
         <textarea class=\"lp-editor-plain\" name=\"{plain}\" rows=\"8\" aria-label=\"{label}\" autocomplete=\"off\">\n{text}</textarea>\
         <input type=\"hidden\" class=\"lp-editor-rich\" name=\"{rich}\" value=\"{html}\" autocomplete=\"off\" disabled></div>",
        plain = html_escape(editor.plain_field),
        label = html_escape(editor.label),
        text = html_escape(&editor.document.plain_text()),
        rich = html_escape(editor.rich_field),
        html = html_escape(editor.document.saved_html()),
    )
}

fn icon(path: &str) -> String {
    format!(
        "<svg class=\"lp-editor-icon\" width=\"20\" height=\"20\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\" focusable=\"false\"><path d=\"{path}\"/></svg>"
    )
}

/// The attributes that connect a button to its action or menu.
fn behaviour(tool: &Tool, id: &str) -> String {
    let name = tool.name;
    match tool.does {
        Does::Toggle | Does::Run => format!("data-action=\"{name}\""),
        Does::Menu => format!(
            "data-menu=\"{name}\" aria-haspopup=\"{}\" aria-expanded=\"false\" aria-controls=\"{id}-{name}\"",
            if matches!(name, "link" | "table") {
                "dialog"
            } else {
                "menu"
            }
        ),
    }
}

fn title(tool: &Tool) -> String {
    if tool.keys.is_empty() {
        tool.label.to_string()
    } else {
        format!("{} ({})", tool.label, tool.keys)
    }
}

fn row_button(tool: &Tool, id: &str) -> String {
    let (name, label) = (tool.name, tool.label);
    let title = title(tool);
    let pressed = match tool.does {
        Does::Toggle => " aria-pressed=\"false\"",
        _ => "",
    };
    let content = match name {
        "font" | "size" => format!(
            "<span data-value=\"{name}\"></span>{}",
            icon("M7 10l5 5 5-5")
        ),
        "color" | "highlight" => format!(
            "{}<span class=\"lp-swatch\" data-swatch=\"{name}\"></span>",
            icon(tool.icon)
        ),
        _ => icon(tool.icon),
    };
    format!(
        "<button type=\"button\" class=\"lp-editor-tool lp-tool-{name} lp-from-{from}\" {behaviour}{pressed} aria-label=\"{label}\" title=\"{title}\" tabindex=\"-1\">{content}</button>",
        from = tool.from.name(),
        behaviour = behaviour(tool, id),
    )
}

/// The tools that can leave the row, in the same order. The stylesheet
/// shows each tool either here or in the row.
fn more_menu(id: &str) -> String {
    let items: String = TOOLS
        .iter()
        .flat_map(|group| group.iter())
        .filter(|tool| tool.from != From::Any)
        .map(|tool| {
            let role = match tool.does {
                Does::Toggle => "menuitemcheckbox",
                _ => "menuitem",
            };
            format!(
                "<button type=\"button\" class=\"lp-editor-item lp-until-{from}\" role=\"{role}\" {behaviour} title=\"{title}\">{icon}<span>{label}</span></button>",
                from = tool.from.name(),
                behaviour = behaviour(tool, id),
                title = title(tool),
                icon = icon(tool.icon),
                label = tool.label,
            )
        })
        .collect();
    menu(id, "more", "menu", "More tools", &items)
}

fn menu(id: &str, name: &str, role: &str, label: &str, content: &str) -> String {
    format!(
        "<div class=\"lp-editor-menu lp-menu-{name}\" id=\"{id}-{name}\" data-name=\"{name}\" role=\"{role}\" aria-label=\"{label}\" hidden>{content}</div>"
    )
}

fn choice_menu(id: &str, name: &str, label: &str, choices: &[Choice], none: bool) -> String {
    let item = |class: &str, text: &str| {
        // Fonts show in their own face. Colours show as a square.
        let sample = match name {
            "color" | "highlight" => {
                format!(
                    "<span class=\"lp-swatch {class}\" aria-hidden=\"true\"></span><span>{text}</span>"
                )
            }
            "font" => format!("<span class=\"{class}\">{text}</span>"),
            _ => format!("<span>{text}</span>"),
        };
        format!(
            "<button type=\"button\" class=\"lp-editor-item\" role=\"menuitemradio\" aria-checked=\"false\" data-choice=\"{class}\">{sample}</button>"
        )
    };
    let mut items = if none {
        item("", "None")
    } else {
        String::new()
    };
    items.extend(choices.iter().map(|c| item(c.class, c.label)));
    menu(id, name, "menu", label, &items)
}

fn table_menu(id: &str) -> String {
    let count = |n: u8, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let grid: String = (1..=5)
        .flat_map(|rows| (1..=7).map(move |cols| (cols, rows)))
        .map(|(cols, rows)| {
            format!(
                "<button type=\"button\" data-grid=\"{cols}x{rows}\" aria-label=\"{}, {}\"></button>",
                count(cols, "column"),
                count(rows, "row")
            )
        })
        .collect();
    let action = |name: &str, label: &str, text: &str| {
        format!(
            "<button type=\"button\" class=\"lp-editor-item\" data-action=\"{name}\" aria-label=\"{label}\">{text}</button>"
        )
    };
    let edit = [
        action("row-add", "Add a row below", "+ Row"),
        action("column-add", "Add a column to the right", "+ Column"),
        action("row-remove", "Remove this row", "− Row"),
        action("column-remove", "Remove this column", "− Column"),
        action("table-remove", "Delete table", "Delete table"),
    ]
    .concat();
    menu(
        id,
        "table",
        "dialog",
        "Table",
        &format!(
            "<div data-when=\"text\"><div class=\"lp-editor-grid\">{grid}</div><p class=\"lp-editor-grid-size\" aria-hidden=\"true\">1 column, 1 row</p></div>\
             <div class=\"lp-editor-table-tools\" data-when=\"table\" hidden>{edit}</div>"
        ),
    )
}

fn link_menu(id: &str) -> String {
    menu(
        id,
        "link",
        "dialog",
        "Link",
        &format!(
            "<label for=\"{id}-link-text\">Text</label><input id=\"{id}-link-text\" data-link=\"text\" type=\"text\" autocomplete=\"off\">\
             <label for=\"{id}-link-url\">Web address</label><input id=\"{id}-link-url\" data-link=\"url\" type=\"text\" inputmode=\"url\" autocomplete=\"off\" aria-describedby=\"{id}-link-error\">\
             <p id=\"{id}-link-error\" class=\"lp-editor-error\" data-link=\"error\" role=\"alert\" hidden>Enter a full address, such as https://example.com</p>\
             <div class=\"lp-editor-actions\"><button type=\"button\" class=\"lp-editor-main\" data-link-action=\"add\">Add link</button>\
             <button type=\"button\" data-link-action=\"cancel\">Cancel</button>\
             <button type=\"button\" data-action=\"link-remove\" hidden>Remove link</button></div>"
        ),
    )
}
