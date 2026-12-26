use std::fs::{OpenOptions, remove_file};
use std::io::Write;

use extraction_m0::journal::Journal;
use extraction_m0::run::Reply;

#[test]
fn a_stopped_run_continues_and_other_conditions_are_refused() {
    let path = std::env::temp_dir().join(format!("m0-journal-{}", std::process::id()));
    let reply = |text: Option<&str>| Reply {
        text: text.map(str::to_owned),
        seconds: 1.5,
    };
    let mut journal = Journal::open(&path, "key").expect("new");
    journal
        .add("a", &reply(Some("line 1\nline 2")))
        .expect("add");
    journal.add("b", &reply(None)).expect("add");
    drop(journal);
    let mut file = OpenOptions::new().append(true).open(&path).expect("open");
    write!(file, "{{\"id\":\"c\",\"rep").expect("partial line");
    drop(file);

    let mut journal = Journal::open(&path, "key").expect("continue");
    assert_eq!(journal.get("a"), Some(reply(Some("line 1\nline 2"))));
    assert_eq!(journal.get("b"), Some(reply(None)));
    assert_eq!(journal.get("c"), None);
    journal.add("c", &reply(Some("x"))).expect("add");
    let journal = Journal::open(&path, "key").expect("continue again");
    assert_eq!(journal.get("c"), Some(reply(Some("x"))));
    assert!(Journal::open(&path, "other").is_err());
    remove_file(&path).expect("remove");
}
