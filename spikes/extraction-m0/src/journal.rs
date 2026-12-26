//! Saves each reply as soon as it arrives, so a stopped run can continue.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{File, OpenOptions, read_to_string};
use std::io::{ErrorKind, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::run::Reply;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    reply: Reply,
}

pub struct Journal {
    file: File,
    saved: BTreeMap<String, Reply>,
}

impl Journal {
    /// `key` identifies the model, prompt and corpus. A file with another key
    /// is refused, so replies from different conditions never mix.
    pub fn open(path: &Path, key: &str) -> Result<Self, Box<dyn Error>> {
        let text = match read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        // A stop during a write can leave a partial last line. Drop it.
        let whole = text.rfind('\n').map_or(0, |end| end + 1);
        let mut lines = text.get(..whole).unwrap_or_default().lines();
        let first = lines.next();
        if first.is_some_and(|found| found != key) {
            return Err("the replies file is from a run with other conditions".into());
        }
        let mut saved = BTreeMap::new();
        for line in lines {
            let entry: Entry = serde_json::from_str(line)?;
            saved.insert(entry.id, entry.reply);
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.set_len(u64::try_from(whole)?)?;
        if first.is_none() {
            writeln!(file, "{key}")?;
        }
        Ok(Self { file, saved })
    }

    pub fn get(&self, id: &str) -> Option<Reply> {
        self.saved.get(id).cloned()
    }

    pub fn add(&mut self, id: &str, reply: &Reply) -> Result<(), Box<dyn Error>> {
        let entry = Entry {
            id: id.to_owned(),
            reply: reply.clone(),
        };
        writeln!(self.file, "{}", serde_json::to_string(&entry)?)?;
        Ok(self.file.sync_data()?)
    }
}
