use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub items: BTreeMap<String, Record>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub written: bool,
    #[serde(default)]
    pub created_file: bool,
    #[serde(default)]
    pub pending: Option<String>,
}

impl Record {
    pub fn agreed(&self, hash: &str, written: bool) -> Self {
        Self {
            hash: Some(hash.into()),
            written,
            created_file: self.created_file,
            pending: None,
        }
    }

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
            None => None,
            Some(_) => record.hash.as_ref().map(|_| Record {
                pending: None,
                ..record.clone()
            }),
        }
    }
}
