//! Prints a host page for the HTML on standard input.
//! Serve `assets/editor.js` and `assets/editor.css` beside it.
use linchpin_editor::{Editor, EditorDocument, Tools, editor_html};
use std::io::Read;

fn main() -> std::io::Result<()> {
    let mut html = String::new();
    std::io::stdin().read_to_string(&mut html)?;
    let document = EditorDocument::new(&html).map_err(std::io::Error::other)?;
    let editor = |id, label, tools| {
        editor_html(&Editor {
            id,
            label,
            plain_field: &format!("{id}_plain"),
            rich_field: &format!("{id}_html"),
            document: &document,
            tools,
        })
    };
    println!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Editor</title>\
         <meta name=\"viewport\" content=\"width=device-width\"><meta name=\"color-scheme\" content=\"light dark\">\
         <link rel=\"stylesheet\" href=\"/editor.css\"><script src=\"/editor.js\" defer></script></head>\
         <body><form method=\"post\">{}<button id=\"save\">Save</button></form>{}</body></html>",
        editor("message", "Message", Tools::All),
        editor("note", "Note", Tools::Basic),
    );
    Ok(())
}
