//! Plain-text messages and a labelled input. Style the containing paragraphs
//! with [data-chat="speaker"], [data-chat="message"] and [data-chat="composer"].
//! Hosts own authorization, form routing and server-side input limits.
use crate::html_escape;

/// Render a labelled paragraph without interpreting instructions, links or markup.
pub fn utterance(speaker: &str, text: &str) -> String {
    let lines = html_escape(text).replace('\n', "<br>");
    format!(
        r#"<p data-chat="speaker"><strong>{}</strong></p><p data-chat="message"><bdi>{lines}</bdi></p>"#,
        html_escape(speaker)
    )
}

/// The surrounding form owns the submission and carries its anti-replay fields.
pub fn composer(name: &str, label: &str, draft: &str, limit: usize, rows: usize) -> String {
    format!(
        r#"<p data-chat="composer"><label>{}<textarea name="{}" rows="{rows}" maxlength="{limit}" autocomplete="off" spellcheck="false">{}</textarea></label></p>"#,
        html_escape(label),
        html_escape(name),
        html_escape(draft)
    )
}

/// A host-routed citation. `value` is an opaque reference, never a URL.
/// The host must authorize it again when the form is submitted.
pub fn citation(label: &str, name: &str, value: &str, disabled: bool) -> String {
    button("citation", label, name, value, disabled)
}

/// A submit button for host-owned actions such as stop or retry.
/// The enclosing form supplies the destination and anti-replay fields.
pub fn action(label: &str, name: &str, value: &str, disabled: bool) -> String {
    button("action", label, name, value, disabled)
}

fn button(part: &str, label: &str, name: &str, value: &str, disabled: bool) -> String {
    let disabled = if disabled { " disabled" } else { "" };
    format!(
        r#"<button data-chat="{part}" type="submit" name="{}" value="{}"{disabled}>{}</button>"#,
        html_escape(name),
        html_escape(value),
        html_escape(label),
    )
}

/// An accessible status region. Keep the region in the DOM while updating
/// its text so assistive technology can announce later changes.
pub fn status(text: &str) -> String {
    format!(
        r#"<p data-chat="status" role="status">{}</p>"#,
        html_escape(text)
    )
}

/// An indeterminate progress indicator for a generation in progress.
/// Remove it when generation reaches a terminal state.
pub fn generation(label: &str, text: &str) -> String {
    format!(
        r#"<div data-chat="generation">{}<progress aria-label="{}"></progress></div>"#,
        status(text),
        html_escape(label),
    )
}

/// One host-supplied feedback action.
pub struct Feedback<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub disabled: bool,
}

/// A labelled group of feedback submit buttons. All text and values are plain
/// text. The host supplies available choices and handles their submission.
pub fn feedback(label: &str, name: &str, choices: &[Feedback<'_>]) -> String {
    let mut html = format!(
        r#"<fieldset data-chat="feedback"><legend>{}</legend>"#,
        html_escape(label)
    );
    for choice in choices {
        html.push_str(&action(choice.label, name, choice.value, choice.disabled));
    }
    html.push_str("</fieldset>");
    html
}

/// A read-only artifact as plain text. The host owns any action applying it.
pub fn artifact(label: &str, text: &str) -> String {
    let lines = html_escape(text).replace('\n', "<br>");
    format!(
        r#"<section data-chat="artifact" aria-label="{}"><p><strong>{}</strong></p><p><bdi>{lines}</bdi></p></section>"#,
        html_escape(label),
        html_escape(label),
    )
}

/// A model choice supplied by the host, which must verify it again on submit.
pub struct Model<'a> {
    pub value: &'a str,
    pub label: &'a str,
    pub disabled: bool,
}

/// A labelled required select. If the selection is missing, unavailable or
/// disabled, the host-provided prompt remains selected and cannot be sent.
pub fn model_selector(
    name: &str,
    label: &str,
    prompt: &str,
    models: &[Model<'_>],
    selected: Option<&str>,
    disabled: bool,
) -> String {
    let valid =
        selected.filter(|s| !s.is_empty() && models.iter().any(|m| m.value == *s && !m.disabled));
    let disabled = if disabled { " disabled" } else { "" };
    let placeholder = if valid.is_none() { " selected" } else { "" };
    let mut html = format!(
        r#"<p data-chat="model"><label>{}<select name="{}" required{disabled}><option value="" disabled{placeholder}>{}</option>"#,
        html_escape(label),
        html_escape(name),
        html_escape(prompt),
    );
    let mut selected_once = false;
    for model in models {
        let selected = if !selected_once && !model.disabled && valid == Some(model.value) {
            selected_once = true;
            " selected"
        } else {
            ""
        };
        let disabled = if model.disabled { " disabled" } else { "" };
        html.push_str(&format!(
            r#"<option value="{}"{selected}{disabled}>{}</option>"#,
            html_escape(model.value),
            html_escape(model.label),
        ));
    }
    html.push_str("</select></label></p>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_can_target_each_part_without_overriding_a_theme() {
        let html = utterance("Guest", "Hello") + &composer("reply", "Reply", "", 500, 6);
        for part in ["speaker", "message", "composer"] {
            assert!(html.contains(&format!(r#"data-chat="{part}""#)));
        }
        assert!(!html.contains("style=") && !html.contains("<style") && !html.contains("<link"));
    }

    #[test]
    fn untrusted_text_cannot_end_the_control_or_supply_html() {
        let text = "</textarea><a href='private'>x</a>\nsecond";
        let control = composer(r#"body" autofocus="yes"#, "<Ask>", text, 100, 5);
        assert!(!control.contains(r#"" autofocus="#) && !control.contains("<Ask>"));
        assert_eq!(control.matches("</textarea>").count(), 1);
        let line = utterance("<script>", text);
        assert!(!line.contains("<script>") && !line.contains("<a ") && line.contains("<br>second"));
    }

    #[test]
    fn fragments_escape_content_and_never_create_a_navigation_target() {
        let hostile = r#"</button><script>alert('x')</script>" autofocus="yes"#;
        let html = citation(hostile, hostile, hostile, false)
            + &action(hostile, hostile, hostile, true)
            + &status(hostile)
            + &generation(hostile, hostile)
            + &feedback(
                hostile,
                hostile,
                &[Feedback {
                    label: hostile,
                    value: hostile,
                    disabled: true,
                }],
            )
            + &artifact(hostile, hostile)
            + &model_selector(
                hostile,
                hostile,
                hostile,
                &[Model {
                    value: hostile,
                    label: hostile,
                    disabled: false,
                }],
                Some(hostile),
                false,
            );
        assert!(!html.contains("<script") && !html.contains(r#"" autofocus=""#));
        assert!(
            !html.contains("href=") && !html.contains("formaction=") && !html.contains("style=")
        );
        assert!(html.contains("&lt;script&gt;") && html.contains(" disabled"));
        assert!(html.contains(r#"role="status""#) && html.contains("<progress"));
    }

    #[test]
    fn model_select_requires_an_enabled_host_choice() {
        let models = [
            Model {
                value: "a",
                label: "A",
                disabled: true,
            },
            Model {
                value: "b",
                label: "B",
                disabled: false,
            },
        ];
        let unknown = model_selector("model", "Model", "Choose", &models, Some("a"), false);
        assert!(unknown.contains(r#"value="" disabled selected"#));
        let selected = model_selector("model", "Model", "Choose", &models, Some("b"), false);
        assert!(selected.contains(r#"value="b" selected"#));
        assert!(selected.contains(r#"value="a" disabled"#));
    }
}
