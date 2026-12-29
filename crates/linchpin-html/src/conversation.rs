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
}
