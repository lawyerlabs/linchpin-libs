//! Standalone, invented equipment manual. No provider or credentials.
use linchpin_chat::Conversation;
use linchpin_guard::Pipeline;
use linchpin_llm::Message;

fn main() {
    let guard = Pipeline::default();
    let mut chat = Conversation::new(1, 256);
    let manual = "Manual v1, page 3. Switch off before cleaning.";
    let first = chat.start(0, manual, "How do I clean it?", &guard).unwrap();
    chat.finish(first.run, Some("Switch off first.".into()))
        .unwrap();
    let next = chat.start(1, manual, "Which page?", &guard).unwrap();
    assert_eq!(
        next.messages[2],
        Message::Assistant("Switch off first.".into())
    );
    chat.finish(next.run, Some("Page 3.".into())).unwrap();
    let last = chat.start(2, manual, "Repeat that.", &guard).unwrap();
    assert_eq!(last.omitted, 1);
    chat.finish(last.run, None).unwrap();
    assert_eq!(chat.revision(), 2);
}
