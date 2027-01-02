# linchpin-editor

A rich-text editor for server-rendered pages. The crate has the toolbar HTML
with its icons and names, the browser script, the stylesheet, and the server
functions that clean the HTML, make the email HTML and make the plain text.

The host supplies its colour tokens, the access rules, the storage and the
send or save action.

## Use

```rust
use linchpin_editor::{Editor, EditorDocument, Tools, editor_html};

fn main() -> Result<(), linchpin_editor::TooComplex> {
    let document = EditorDocument::new("<p>Hello</p>")?;
    let html = editor_html(&Editor {
        id: "message",
        label: "Message",
        plain_field: "message_plain",
        rich_field: "message_html",
        document: &document,
        tools: Tools::All,
    });
    assert!(html.contains("message_html"));

    // After the form post:
    let saved = EditorDocument::from_form(Some("<p><b>Hello</b></p>"), None)?;
    assert_eq!(saved.saved_html(), "<p><strong>Hello</strong></p>");
    assert_eq!(saved.plain_text(), "Hello");
    Ok(())
}
```

Put `editor_html` in a form. Serve `EDITOR_JS`, `EDITOR_CSS` and
`EDITOR_JS_LICENCES` from the same origin as the page. Load the script with
`defer`. `examples/host.rs` prints a full page.

- Limit the request size in the host, as for any form. HTML that is nested more
  than about 200 levels, or makes more than 20,000 elements, gives the error
  `TooComplex`. Show the person a message and keep their text in the form. The
  editor uses the plain copy for such a paste, or shows a message. It also
  refuses a change that makes the text larger than the server accepts.
- The browser sends one field: the rich field when the script runs, and the
  plain field when it does not. `EditorDocument::from_form` reads both. A save
  without the script replaces the formatted text with plain text.
- `Tools::All` shows one row at every width. Tools that do not fit go into
  More. Widths of the toolbar: 780 px for all tools, 460 px for a side panel,
  and a phone set below that. These widths are larger on a touch screen. A touch screen gets 44 px buttons.
- `Tools::Basic` has bold, italic, bulleted list and link.
- Both cleaners drop text that the source hides: `hidden`, `display:none`
  and `visibility:hidden`. `mso-hide:all` alone hides text in Outlook only, so
  that text stays. They read comments, quotes, `!important` and values that are
  not valid, but not CSS escapes,
  rules such as `@media`, or style sheets.
- The plain text writes the address of a link after its text, unless the two
  are the same.
- Show saved HTML in an element with the class `lp-content`.
- The stylesheet reads the host tokens (for example `--surface-canvas` and
  `--line-focus`) and has light and dark fallbacks. The page stays white in
  both views, because the email is white.

## Security

Saved HTML has only the tags, links and classes of the fixed list. It has no
`style` attribute. The editor works under `script-src 'self'` and
`style-src 'self'` with no exception. Pasted and dropped HTML is cleaned as a
string before it reaches the page. The server must still clean each
submission, and `EditorDocument` does this.

## Marks from the host

A host can mark phrases for display. The saved, mailed and copied text does
not change.

- On the server: `EditorDocument::marked_html(phrase)`.
- In the editor: dispatch `lp-editor-marks` on the editor element, with a list
  of phrases in `detail`. An empty list removes the marks.

The editor element dispatches `lp-editor-change` after each change.

## Build and tests

`assets/build.sh` makes `editor.js` and its licence list from the versions in
`package-lock.json`, and tests the browser cleaner. `cargo test` and
`assets/sanitize.test.mjs` run the same cases from `tests/sanitize-cases.json`
on the two cleaners. `assets/browser.test.mjs` runs the example page in Chrome
under a strict CSP; the command is at the top of the file. CI runs all of
them, checks that `editor.js` matches its source, and looks for known
advisories in the packages.

**Not tested:** paste from the real Word, Excel and Google Docs apps, and
browsers other than Chrome. The clipboard tests use simulated content.
