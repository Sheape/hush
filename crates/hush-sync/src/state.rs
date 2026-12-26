//! What hush last wrote on a machine. Kept there, so that it goes with the files.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub items: BTreeMap<String, Record>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Of the value when hush last saw it as wanted. No values: they may be private.
    #[serde(default)]
    pub hash: Option<String>,
    /// hush put it there. Otherwise it was there already and agreed with the manifest, and
    /// is the user's even after hush has updated it.
    #[serde(default)]
    pub written: bool,
    /// The file did not exist before.
    #[serde(default)]
    pub created_file: bool,
    /// Set before a write and cleared after it. Still there means the write was cut short.
    #[serde(default)]
    pub pending: Option<String>,
}

impl Record {
    /// The record of something that is as the manifest wants it.
    pub fn agreed(&self, hash: &str, written: bool) -> Self {
        Self {
            hash: Some(hash.into()),
            written,
            created_file: self.created_file,
            pending: None,
        }
    }

    /// Whether it is hush's once hush has replaced what was there.
    pub fn ours_after_change(&self) -> bool {
        self.written || self.hash.is_none()
    }
}

impl State {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    pub fn text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("plain data");
        text.push('\n');
        text
    }

    /// The record of an item, with an unfinished write settled by what is there now.
    pub fn last(&self, id: &str, actual: Option<&str>) -> Option<Record> {
        let record = self.items.get(id)?;
        let Some(pending) = &record.pending else {
            return Some(record.clone());
        };
        match actual {
            Some(hash) if hash == pending => Some(Record {
                hash: Some(hash.into()),
                written: record.ours_after_change(),
                pending: None,
                ..record.clone()
            }),
            // Taken away to be replaced, or not there yet.
            None => None,
            Some(_) => record.hash.as_ref().map(|_| Record {
                pending: None,
                ..record.clone()
            }),
        }
    }
}
