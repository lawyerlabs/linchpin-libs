//! Shared staff catalogue markup.
use super::html_escape;
use super::icons::{Icon, icon};
use std::fmt;

/// A button. The kind sets the look: one `main` button for each screen, `soft` for other actions, `quiet` for the
/// least prominent ones, `danger` for one that removes something, and `icon` for a common action with no room for words.
/// It sends no form unless `submit` says so. Text and values are plain text; this type escapes them.
pub struct Button {
    class: &'static str,
    submit: bool,
    attributes: String,
    content: String,
}

impl Button {
    fn new(class: &'static str, label: &str) -> Self {
        Self {
            class,
            submit: false,
            attributes: String::new(),
            content: html_escape(label),
        }
    }
    pub fn main(label: &str) -> Self {
        Self::new("main-button", label)
    }
    pub fn soft(label: &str) -> Self {
        Self::new("soft-button", label)
    }
    pub fn quiet(label: &str) -> Self {
        Self::new("quiet-button", label)
    }
    pub fn danger(label: &str) -> Self {
        Self::new("danger-button", label)
    }
    /// Looks like a link. In a list it is the name of the item, and it opens the item.
    pub fn link(label: &str) -> Self {
        Self::new("link-button", label)
    }
    /// Only an icon. `name` is the accessible name and the tooltip.
    pub fn icon(which: Icon, name: &str) -> Self {
        let button = Self {
            class: "icon-button",
            submit: false,
            attributes: String::new(),
            content: icon(which),
        };
        button.named(name).attr("title", name)
    }
    /// A part of the frame, such as the rail or the tool strip. `content` is finished HTML.
    pub fn frame(class: &'static str, content: &str) -> Self {
        Self {
            class,
            submit: false,
            attributes: String::new(),
            content: content.to_owned(),
        }
    }
    pub fn submit(mut self) -> Self {
        self.submit = true;
        self
    }
    /// Set a trusted attribute name to an escaped value. Use only names chosen by the caller’s code.
    pub fn attr(mut self, name: &str, value: &str) -> Self {
        self.attributes
            .push_str(&format!(" {name}=\"{}\"", html_escape(value)));
        self
    }
    /// The form field that tells the server which button a person used.
    pub fn sends(self, name: &str, value: &str) -> Self {
        self.submit().attr("name", name).attr("value", value)
    }
    pub fn id(self, id: &str) -> Self {
        self.attr("id", id)
    }
    /// An accessible name that says more than the label. It must start with the label.
    pub fn named(self, name: &str) -> Self {
        self.attr("aria-label", name)
    }
    fn flag(mut self, name: &str, on: bool) -> Self {
        if on {
            self.attributes.push_str(&format!(" {name}"));
        }
        self
    }
    /// A script shows it when it is needed.
    pub fn hidden(self) -> Self {
        self.flag("hidden", true)
    }
    pub fn disabled(self, on: bool) -> Self {
        self.flag("disabled", on)
    }
    /// The word for a phone, where the header has little room.
    pub fn short(mut self, label: &str) -> Self {
        self.content = format!(
            "<span class=\"long-name\">{}</span><span class=\"short-name\">{}</span>",
            self.content,
            html_escape(label)
        );
        self
    }
}

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.submit { "submit" } else { "button" };
        write!(
            f,
            "<button type=\"{kind}\" class=\"{}\"{}>{}</button>",
            self.class, self.attributes, self.content
        )
    }
}

/// A message about the page or the last action. `html` is finished HTML. A screen reader says `good` and `info` when
/// it is ready, and `warn` and `bad` at once.
pub struct Message {
    tone: &'static str,
    role: &'static str,
    icon: Icon,
    id: String,
    html: String,
}

impl Message {
    fn new(tone: &'static str, role: &'static str, icon: Icon, html: &str) -> Self {
        Self {
            tone,
            role,
            icon,
            id: String::new(),
            html: html.to_owned(),
        }
    }
    pub fn good(html: &str) -> Self {
        Self::new("good", "status", Icon::Check, html)
    }
    pub fn info(html: &str) -> Self {
        Self::new("info", "status", Icon::Info, html)
    }
    pub fn warn(html: &str) -> Self {
        Self::new("warn", "alert", Icon::Warn, html)
    }
    pub fn bad(html: &str) -> Self {
        Self::new("bad", "alert", Icon::Cross, html)
    }
    pub fn id(mut self, id: &str) -> Self {
        self.id = format!(" id=\"{}\"", html_escape(id));
        self
    }
    /// Takes the focus when the page opens, for a result far down a long page.
    pub fn focused(mut self) -> Self {
        self.id.push_str(" tabindex=\"-1\" autofocus");
        self
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            tone,
            role,
            id,
            html,
            ..
        } = self;
        write!(
            f,
            "<div{id} class=\"message\" data-tone=\"{tone}\" role=\"{role}\">{}<div>{html}</div></div>",
            icon(self.icon)
        )
    }
}

/// A form field: the label, the control, and then help or an error. All but the ID are finished HTML.
pub fn field(id: &str, label: &str, control: &str, note: &str) -> String {
    format!(
        "<div class=\"field\"><label for=\"{}\">{label}</label>{control}{note}</div>",
        html_escape(id)
    )
}

/// What a list says when it has no items. `html` is finished HTML.
pub fn empty(html: &str) -> String {
    format!("<p class=\"empty\">{html}</p>")
}

/// What a list column holds. The kind decides where the cell goes when the list is narrow.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The name of the item. Each list has one, and it comes first.
    Name(&'static str),
    /// A short fact.
    Fact(&'static str),
    /// The state of the item. It stands at the right edge, before the actions. In a narrow list without actions it
    /// stands at the end of the name's line.
    State(&'static str),
    /// A detail that goes below the name when there is no room for its column.
    Detail(&'static str),
    /// The actions for the item.
    Actions(&'static str),
}

impl Column {
    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::Name(name) => (name, "cell-name"),
            Self::Fact(name) => (name, "cell-fact"),
            Self::State(name) => (name, "cell-state"),
            Self::Detail(name) => (name, "cell-detail"),
            Self::Actions(name) => (name, "cell-actions"),
        }
    }
}

/// The label of an action in a list. A narrow list shows only the icon, so the action must also have an
/// accessible name with the item in it. `words` is finished HTML.
pub fn action_label(which: Icon, words: &str) -> String {
    format!("{}<span class=\"action-label\">{words}</span>", icon(which))
}

/// A list of items. `rows` has finished HTML: one cell for each column. The state and then the actions come last,
/// whatever the order of `columns`, so that each list has them in the same place. `label` is the ID of the heading.
/// The roles repeat what the elements mean, because a browser drops that when the style sheet lays a table
/// out as rows on a phone. The region takes the focus, so that a person can scroll it with the keyboard.
pub fn table(
    label: &str,
    columns: &[Column],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> String {
    mixed_table(label, columns, rows.into_iter().map(|cells| (cells, None)))
}

/// A list where **Edit** in a row opens the fields of the item below that row. The fields are in the page also when
/// they are closed, so a form around the list sends all of them.
pub fn edit_table(
    label: &str,
    columns: &[Column],
    rows: impl IntoIterator<Item = (Vec<String>, Editor)>,
) -> String {
    mixed_table(
        label,
        columns,
        rows.into_iter()
            .map(|(cells, editor)| (cells, Some(editor))),
    )
}

pub struct Editor {
    /// The name of the item, escaped.
    pub name: String,
    pub fields: String,
    pub open: bool,
}

/// A list with read-only and editable rows. Use `None` for a read-only row.
/// Cell values and editor fields are finished HTML.
pub fn mixed_table(
    label: &str,
    columns: &[Column],
    rows: impl Iterator<Item = (Vec<String>, Option<Editor>)>,
) -> String {
    let label = html_escape(label);
    let mut order: Vec<usize> = (0..columns.len()).collect();
    order.sort_by_key(|at| match columns[*at] {
        Column::State(_) => 1,
        Column::Actions(_) => 2,
        _ => 0,
    });
    let head: String = order
        .iter()
        .map(|at| {
            let (name, class) = columns[*at].parts();
            format!("<th scope=\"col\" role=\"columnheader\" class=\"{class}\">{name}</th>")
        })
        .collect();
    let body: String = rows
        .map(|(mut cells, editor)| {
            debug_assert_eq!(cells.len(), columns.len(), "a row must have one cell for each column");
            let mut below_row = String::new();
            if let Some(Editor { name, fields, open }) = editor {
                let open = if open { " open" } else { "" };
                let edit = action_label(Icon::Draft, "Edit");
                if let Some(at) = columns.iter().position(|column| matches!(column, Column::Actions(_))) {
                    let toggle = format!(
                        "<details class=\"row-edit\"{open}><summary class=\"row-action\" aria-label=\"Edit {name}\">{edit}</summary></details>"
                    );
                    cells[at].insert_str(0, &toggle);
                }
                below_row = format!("<tr role=\"row\" class=\"row-editor\"><td role=\"cell\" colspan=\"{}\">{fields}</td></tr>", columns.len());
            }
            let below: String = columns
                .iter()
                .zip(&cells)
                .filter(|(column, _)| matches!(column, Column::Detail(_)))
                .map(|(_, cell)| format!("<div class=\"narrow\">{cell}</div>"))
                .collect();
            let cells: String = order
                .iter()
                .map(|at| match (columns[*at], &cells[*at]) {
                    (Column::Name(_), cell) => format!("<th scope=\"row\" role=\"rowheader\" class=\"cell-name\">{cell}{below}</th>"),
                    (column, cell) => format!("<td role=\"cell\" class=\"{}\">{cell}</td>", column.parts().1),
                })
                .collect();
            format!("<tr role=\"row\">{cells}</tr>{below_row}")
        })
        .collect();
    format!(
        "<div class=\"table-scroll\" role=\"region\" aria-labelledby=\"{label}\" tabindex=\"0\"><table class=\"list-table\" role=\"table\" aria-labelledby=\"{label}\">\
         <thead role=\"rowgroup\"><tr role=\"row\">{head}</tr></thead><tbody role=\"rowgroup\">{body}</tbody></table></div>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_sends_a_form_only_when_the_page_asks() {
        assert!(
            Button::soft("Save")
                .to_string()
                .starts_with("<button type=\"button\"")
        );
        assert!(
            Button::soft("Save")
                .submit()
                .to_string()
                .starts_with("<button type=\"submit\"")
        );
        let sends = Button::soft("Save").sends("do", "save").to_string();
        assert!(
            sends.contains("type=\"submit\"") && sends.contains("name=\"do\" value=\"save\""),
            "{sends}"
        );
    }

    /// Names of members, files and plugins go into buttons.
    #[test]
    fn a_button_escapes_its_text_and_its_values() {
        let hostile = "\"><script>";
        let html = Button::soft(hostile)
            .short(hostile)
            .named(hostile)
            .sends("do", hostile)
            .to_string();
        assert!(!html.contains("<script"), "{html}");
        assert!(
            !Button::icon(Icon::Bin, hostile)
                .to_string()
                .contains("<script")
        );
    }

    #[test]
    fn an_icon_button_has_a_name() {
        let html = Button::icon(Icon::Bin, "Delete Lease").to_string();
        assert!(
            html.contains("aria-label=\"Delete Lease\"") && html.contains("title=\"Delete Lease\""),
            "{html}"
        );
    }

    /// A screen reader must interrupt for a problem, and must not for a success.
    #[test]
    fn only_a_problem_interrupts() {
        for message in [Message::good("x"), Message::info("x")] {
            assert!(message.to_string().contains("role=\"status\""));
        }
        for message in [Message::warn("x"), Message::bad("x")] {
            assert!(message.to_string().contains("role=\"alert\""));
        }
    }

    #[test]
    fn a_label_points_to_its_control() {
        let html = field("firm", "Firm name", "<input id=\"firm\">", "");
        assert!(
            html.contains("<label for=\"firm\">Firm name</label><input id=\"firm\">"),
            "{html}"
        );
    }

    #[test]
    fn a_detail_is_in_its_column_and_below_the_name() {
        let html = table(
            "h",
            &[
                Column::Name("Title"),
                Column::State("State"),
                Column::Detail("Saved"),
            ],
            [vec![
                "Lease".to_owned(),
                "Draft".to_owned(),
                "Monday".to_owned(),
            ]],
        );
        assert!(
            html.contains("class=\"cell-name\">Lease<div class=\"narrow\">Monday</div></th>"),
            "{html}"
        );
        assert!(html.contains("class=\"cell-detail\">Monday</td>"), "{html}");
        assert_eq!(
            html.matches("Draft").count(),
            1,
            "only a detail has two places: {html}"
        );
    }

    #[test]
    fn the_state_and_the_actions_come_last_with_the_fields_below_the_row() {
        let columns = [
            Column::Name("Name"),
            Column::Actions("Actions"),
            Column::State("State"),
            Column::Detail("Saved"),
        ];
        let editor = |open| Editor {
            name: "Ada".into(),
            fields: "<input>".into(),
            open,
        };
        let row = || {
            ["Ada", "Remove", "Done", "Monday"]
                .map(str::to_owned)
                .to_vec()
        };
        let html = edit_table(
            "h",
            &columns,
            [(row(), editor(false)), (row(), editor(true))],
        );
        let (head, body) = html.split_once("</thead>").unwrap();
        let places = |html: &str, words: [&str; 3]| words.map(|word| html.find(word).unwrap());
        assert!(
            places(head, [">Saved<", ">State<", ">Actions<"]).is_sorted(),
            "{head}"
        );
        assert!(
            places(body, ["\">Monday</td>", ">Done<", "Remove"]).is_sorted(),
            "{body}"
        );
        assert!(
            body.contains("class=\"row-editor\"><td role=\"cell\" colspan=\"4\"><input></td>"),
            "{body}"
        );
        assert_eq!(body.matches("<details class=\"row-edit\" open>").count(), 1);
    }

    #[test]
    fn a_mixed_table_has_edit_controls_only_for_editable_rows() {
        let columns = [Column::Name("Name"), Column::Actions("Actions")];
        let rows = [
            (vec!["Uneditable".into(), String::new()], None),
            (
                vec!["Editable".into(), String::new()],
                Some(Editor {
                    name: "Editable".into(),
                    fields: "<input>".into(),
                    open: false,
                }),
            ),
        ];
        let html = mixed_table("h", &columns, rows.into_iter());
        assert!(html.contains("Uneditable"));
        assert!(html.contains("aria-label=\"Edit Editable\""));
        assert_eq!(html.matches("class=\"row-editor\"").count(), 1);
    }

    /// `display: grid` drops the meaning of table elements, so each one has its role.
    #[test]
    fn each_part_of_a_list_has_its_role() {
        let html = table(
            "h",
            &[Column::Name("Name"), Column::Actions("Delete")],
            [vec!["A".to_owned(), "B".to_owned()]],
        );
        for (tag, role) in [
            ("<tr", "row"),
            ("<thead", "rowgroup"),
            ("<tbody", "rowgroup"),
            ("<td", "cell"),
            ("<table", "table"),
        ] {
            for part in html.split(tag).skip(1) {
                assert!(
                    part.split('>')
                        .next()
                        .unwrap()
                        .contains(&format!("role=\"{role}\"")),
                    "{tag} in {html}"
                );
            }
        }
        assert_eq!(html.matches("role=\"columnheader\"").count(), 2);
        assert_eq!(html.matches("role=\"rowheader\"").count(), 1);
    }
}
