use linchpin_editor::allowlist::{ALIGNMENTS, COLORS, Choice, FONTS, HIGHLIGHTS, SIZES};
use linchpin_editor::{
    EDITOR_CSS, EDITOR_JS, Editor, EditorDocument, Tools, editor_html, sanitize_html,
    to_email_html, to_plain_text,
};
use serde_json::Value;

fn page(document: &EditorDocument, tools: Tools) -> String {
    editor_html(&Editor {
        id: "e\"1",
        label: "Message <b>",
        plain_field: "body",
        rich_field: "body_html",
        document,
        tools,
    })
}

/// `assets/sanitize.test.mjs` runs the same cases on the browser code.
#[test]
fn shared_cases_clean_as_written_and_stay_clean() {
    let cases: Value = serde_json::from_str(include_str!("../sanitize-cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let [name, input, expected] = [0, 1, 2].map(|i| case[i].as_str().unwrap());
        let clean = sanitize_html(input);
        assert_eq!(clean, expected, "{name}");
        assert_eq!(sanitize_html(&clean), clean, "{name}: cleaned again");
    }
}

#[test]
fn the_browser_uses_the_same_allowlist() {
    let browser: Value =
        serde_json::from_str(include_str!("../../assets/editor-src/allowlist.json")).unwrap();
    let server: [(&str, &[Choice]); 5] = [
        ("font-family", FONTS),
        ("font-size", SIZES),
        ("color", COLORS),
        ("background-color", HIGHLIGHTS),
        ("text-align", ALIGNMENTS),
    ];
    assert_eq!(browser.as_object().unwrap().len(), server.len());
    for (property, choices) in server {
        let listed: Vec<[&str; 3]> = choices.iter().map(|c| [c.class, c.label, c.css]).collect();
        assert_eq!(browser[property], serde_json::json!(listed), "{property}");
        for choice in choices {
            assert!(EDITOR_CSS.contains(&format!(".{} {{", choice.class)));
            assert!(EDITOR_JS.contains(choice.class));
        }
    }
}

#[test]
fn deep_nesting_keeps_the_text_and_does_not_overflow() {
    for (tag, depth) in [
        ("b", 150),
        ("b", 20_000),
        ("span", 20_000),
        ("div", 50_000),
        ("table><tr><td", 20_000),
        ("ul><li", 20_000),
        ("blockquote", 20_000),
    ] {
        let input = format!("{}deep", format!("<{tag}>").repeat(depth));
        let document = EditorDocument::new(&input);
        assert!(document.plain_text().contains("deep"), "{tag}");
        assert!(document.email_html().contains("deep"), "{tag}");
        assert_eq!(sanitize_html(document.saved_html()), document.saved_html());
    }
}

#[test]
fn reopened_formatting_cannot_multiply_the_nodes() {
    // Each paragraph opens all the unclosed tags again.
    let open: String = (0..150).map(|n| format!("<b id={n}>")).collect();
    let html = sanitize_html(&format!("<p>{open}{}", "<p>x".repeat(50_000)));
    assert!(
        html.contains('x') && html.len() < 1_000_000,
        "{}",
        html.len()
    );
}

#[test]
fn email_has_inline_styles_and_no_classes() {
    let html = to_email_html(
        "<p class=lp-align-right><span class='lp-font-courier lp-color-red'>Hi</span></p><p></p><table><tr><th>A</th><td>B</td></tr></table>",
    );
    assert!(!html.contains("class="), "{html}");
    assert!(html.contains("text-align:right"), "{html}");
    assert!(
        html.contains("font-family:&#39;Courier New&#39;, monospace;color:#b3261e"),
        "{html}"
    );
    assert!(html.contains("border-collapse:collapse"), "{html}");
    // An empty line must keep its height.
    assert!(
        html.contains("<p style=\"margin:0 0 8px\"><br></p>"),
        "{html}"
    );
}

#[test]
fn plain_text_keeps_the_structure() {
    for (html, expected) in [
        ("<p>One</p><p></p><p>Two<br>Three</p>", "One\n\nTwo\nThree"),
        ("<div>left</div><div>right</div>", "left\nright"),
        (
            "<div>intro<p>paragraph</p>tail</div><ul><li>Parent<ul><li>Child</li></ul></li></ul>",
            "intro\nparagraph\ntail\n- Parent\n  - Child",
        ),
        (
            "<ol start=3><li><p>a</p></li><li><p>b</p></li></ol>",
            "3. a\n4. b",
        ),
        (
            "<p>x</p><table><tr><td><p>A</p><p>B</p></td><td><p>C</p></td></tr><tr><td>1</td><td>2</td></tr></table>",
            "x\nA / B\tC\n1\t2",
        ),
        (
            "<p><a href='https://example.test/q'>Quote</a> <a href='https://example.test/'>https://example.test</a></p>",
            "Quote (https://example.test/q) https://example.test",
        ),
        ("<div>\n  <p>A\n  b</p>\n  <p>C</p>\n</div>", "A b\nC"),
        ("<p>First<br><br></p><p>Next</p>", "First\n\nNext"),
        ("<pre>a  b\n  c\n</pre><p>d</p>", "a  b\n  c\nd"),
        ("<p>a  b&nbsp;c &lt;d&gt;</p>", "a  b c <d>"),
    ] {
        assert_eq!(to_plain_text(html), expected, "{html}");
    }
}

#[test]
fn a_form_gives_one_document() {
    let rich = EditorDocument::from_form(Some("<p><b>A</b></p>"), None);
    assert_eq!(rich.saved_html(), "<p><strong>A</strong></p>");
    let plain = EditorDocument::from_form(None, Some("1 < 2 & <b>\r\n\r\nend"));
    assert_eq!(
        plain.saved_html(),
        "<p>1 &lt; 2 &amp; &lt;b&gt;</p><p></p><p>end</p>"
    );
    assert_eq!(plain.plain_text(), "1 < 2 & <b>\n\nend");
    for text in ["A\n", "A\n\n", "\n\nA", "a   b\n  c", "\n"] {
        assert_eq!(EditorDocument::from_plain_text(text).plain_text(), text);
    }
    assert_eq!(EditorDocument::from_form(None, None).saved_html(), "");
}

#[test]
fn marks_are_for_display_only() {
    let document = EditorDocument::new(
        "<p>A &amp; B's <a href='https://example.test/?a&amp;b'>alpha</a> Alpha &amp;lt;</p>",
    );
    let marked = document.marked_html("a & b's");
    assert!(
        marked.contains("<mark class=\"lp-mark\">A &amp; B&#39;s</mark>"),
        "{marked}"
    );
    assert_eq!(document.marked_html("alpha").matches("<mark").count(), 2);
    // Escaped text is one character, and attributes are not text.
    for phrase in ["amp", "lt;x", "example", "lp-", ""] {
        assert_eq!(
            document.marked_html(phrase),
            document.saved_html(),
            "{phrase}"
        );
    }
    assert_eq!(sanitize_html(&marked), document.saved_html());
}

#[test]
fn without_the_script_it_is_a_plain_text_box() {
    let document = EditorDocument::new("<p>Hello &lt;world&gt;</p>");
    let html = page(&document, Tools::All);
    assert!(html.contains("class=\"lp-editor-bar\" hidden"), "{html}");
    assert!(html.contains("name=\"body\""), "{html}");
    assert!(html.contains("Hello &lt;world&gt;</textarea>"), "{html}");
    let rich = html.split("<input type=\"hidden\"").nth(1).unwrap();
    assert!(
        rich.contains("name=\"body_html\"") && rich.contains(" disabled>"),
        "{rich}"
    );
    assert!(html.contains("id=\"e&quot;1\"") && html.contains("Message &lt;b&gt;"));
    assert!(!html.contains("style=") && !html.contains("<script") && !html.contains(" on"));
}

#[test]
fn every_tool_has_a_name_and_can_be_reached() {
    let html = page(&EditorDocument::default(), Tools::All);
    let (row, menus) = html.split_once("lp-editor-menu").unwrap();
    let names = [
        "Font",
        "Size",
        "Bold",
        "Italic",
        "Underline",
        "Strikethrough",
        "Text colour",
        "Highlight",
        "Bulleted list",
        "Numbered list",
        "Alignment",
        "Link",
        "Table",
        "Undo",
        "Redo",
        "Clear formatting",
        "More tools",
    ];
    let mut from = 0;
    for name in names {
        let at = row[from..].find(&format!("aria-label=\"{name}\""));
        from += at.unwrap_or_else(|| panic!("{name} is missing or out of order"));
    }
    assert_eq!(row.matches("<button").count(), names.len());
    assert_eq!(row.matches("title=\"").count(), names.len());
    // A tool that can leave the row has a place in More.
    for size in ["small", "phone", "side", "full"] {
        assert_eq!(
            row.matches(&format!("lp-from-{size}")).count(),
            menus.matches(&format!("lp-until-{size}")).count(),
            "{size}"
        );
    }
    let basic = page(&EditorDocument::default(), Tools::Basic);
    assert_eq!(basic.matches("lp-editor-tool lp-tool").count(), 4);
    assert!(!basic.contains("More tools"));
}

#[test]
fn the_script_is_self_hosted() {
    for host in ["cdn.", "unpkg", "esm.sh", "googleapis"] {
        assert!(!EDITOR_JS.contains(host), "{host}");
    }
}
