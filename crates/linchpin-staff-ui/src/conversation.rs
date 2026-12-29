//! Plain text inside the staff shell. Callers own source authorization and form routing.
use crate::html_escape;

/// Render a labelled paragraph without interpreting instructions, links or markup.
pub fn utterance(speaker: &str, text: &str) -> String {
    let lines = html_escape(text).replace('\n', "<br>");
    format!(
        "<p><strong>{}</strong></p><p><bdi>{lines}</bdi></p>",
        html_escape(speaker)
    )
}

/// The surrounding form owns the submission and carries its anti-replay fields.
pub fn composer(label: &str, draft: &str, limit: usize) -> String {
    format!(
        r#"<p><label>{}<textarea name="question" rows="3" maxlength="{limit}" autocomplete="off" spellcheck="false">{}</textarea></label></p>"#,
        html_escape(label),
        html_escape(draft)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_text_cannot_end_the_control_or_supply_html() {
        let text = "</textarea><a href='private'>x</a>\nsecond";
        let control = composer("Ask", text, 100);
        assert_eq!(control.matches("</textarea>").count(), 1);
        let line = utterance("<script>", text);
        assert!(!line.contains("<script>") && !line.contains("<a ") && line.contains("<br>second"));
    }
}
