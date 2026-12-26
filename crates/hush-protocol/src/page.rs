pub use crate::page_media::*;
use hush_core::{ids::AgentId, time::Timestamp};
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 256 * 1024;
pub const HISTORY_LIMIT: usize = 50;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    /// Zero until the first save.
    pub revision: u64,
    pub markdown: String,
    pub agent: Option<AgentId>,
    pub updated_at: Timestamp,
    /// Newest first, even when reading an older revision.
    pub history: Vec<Revision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub revision: u64,
    pub agent: Option<AgentId>,
    pub updated_at: Timestamp,
}

impl Revision {
    pub fn page(self, markdown: String, history: Vec<Revision>) -> Page {
        Page {
            revision: self.revision,
            markdown,
            agent: self.agent,
            updated_at: self.updated_at,
            history,
        }
    }
}
