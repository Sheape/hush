//! The places on a machine that each hold one managed thing, and reading them.

use crate::{
    edit::{Entry, MARKDOWN},
    manifest::Name,
    mcp::{self, Table},
    places::Places,
    secret,
    target::{Content, Node, Probe, Target, Want},
    tree::{self, MARKER, Tree, hex},
    versions::version_in,
};
use hush_core::harness::HarnessKind;
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    /// A folder in `~/.agents/skills`.
    Skill(Name),
    /// The way to it for a harness that looks elsewhere.
    Link(HarnessKind, Name),
    Server(HarnessKind, Name),
    /// The marked lines in an instructions file. The path has no links in it.
    Block(String),
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Skill(name) => write!(f, "skill/{}", name.as_str()),
            Self::Link(kind, name) => write!(f, "link/{}/{}", kind.slug(), name.as_str()),
            Self::Server(kind, name) => write!(f, "mcp/{}/{}", kind.slug(), name.as_str()),
            Self::Block(path) => write!(f, "instructions{path}"),
        }
    }
}

impl Slot {
    /// As the manifest calls it.
    pub fn name(&self) -> &str {
        match self {
            Self::Skill(name) | Self::Link(_, name) | Self::Server(_, name) => name.as_str(),
            Self::Block(_) => "instructions",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        let (what, rest) = id.split_once('/')?;
        let pair = || {
            let (slug, name) = rest.split_once('/')?;
            let kind = HarnessKind::ALL.into_iter().find(|k| k.slug() == slug)?;
            Some((kind, Name::new(name)?))
        };
        match what {
            "skill" => Name::new(rest).map(Self::Skill),
            "link" => pair().map(|(kind, name)| Self::Link(kind, name)),
            "mcp" => pair().map(|(kind, name)| Self::Server(kind, name)),
            "instructions" => Some(Self::Block(format!("/{rest}"))),
            _ => None,
        }
    }
}

/// What a slot holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// Only the keys hush manages, in the harness's spelling.
    Server(Entry),
    Text(String),
    Tree(Tree),
    /// A link to the skill of the same name in `~/.agents/skills`.
    Link,
    /// Something else where the link should be: a link to elsewhere, or a file or folder.
    Other(String),
}

impl Held {
    pub fn hash(&self) -> String {
        let text = match self {
            Self::Tree(tree) => return tree.hash(),
            Self::Server(entry) => sorted(&Json::Object(entry.clone())),
            Self::Text(text) => text.clone(),
            Self::Link => "link".into(),
            Self::Other(what) => format!("other {what}"),
        };
        hex(&Sha256::digest(text))
    }

    /// Lines for a person, without secrets. What the manifest says too may be shown.
    pub fn show(&self, kind: Option<HarnessKind>, manifest: Option<&Held>) -> Vec<String> {
        match self {
            Self::Text(text) => text.lines().map(secret::mask).collect(),
            Self::Link => vec!["link to ~/.agents/skills".into()],
            Self::Other(what) => vec![what.clone()],
            Self::Tree(tree) => tree
                .iter()
                .map(|(path, entry)| match entry {
                    tree::Entry::File { bytes, .. } => {
                        // Enough to tell two versions of a file apart.
                        let hash = hex(&Sha256::digest(bytes)[..4]);
                        format!("{path}  {} bytes, {hash}", bytes.len())
                    }
                    tree::Entry::Link(to) => format!("{path} -> {to}"),
                })
                .collect(),
            Self::Server(entry) => {
                let known = match manifest {
                    Some(Held::Server(known)) => Some(known),
                    _ => None,
                };
                show_server(kind, entry, known)
            }
        }
    }
}

/// JSON with sorted keys, whatever features serde_json was built with.
fn sorted(value: &Json) -> String {
    match value {
        Json::Object(map) => {
            let map: BTreeMap<_, _> = map.iter().map(|(k, v)| (k, sorted(v))).collect();
            format!("{map:?}")
        }
        Json::Array(items) => format!("{:?}", items.iter().map(sorted).collect::<Vec<_>>()),
        other => other.to_string(),
    }
}

fn show_server(kind: Option<HarnessKind>, entry: &Entry, known: Option<&Entry>) -> Vec<String> {
    let mut lines = vec![];
    let sorted: BTreeMap<_, _> = entry.iter().collect();
    for (key, value) in sorted {
        let known = known.and_then(|k| k.get(key));
        match value {
            Json::Object(values) => {
                let values: BTreeMap<_, _> = values.iter().collect();
                for (name, value) in values {
                    let text = value.as_str().unwrap_or_default();
                    let known = known.and_then(|k| k.get(name)?.as_str());
                    // Codex has names of variables here, not values.
                    let shown = match (kind, key.as_str()) {
                        (Some(HarnessKind::Codex), "env_http_headers") => secret::mask(text),
                        _ => secret::mask_value(text, known),
                    };
                    lines.push(format!("{key}.{name} = {shown}"));
                }
            }
            Json::Array(items) => {
                let items: Vec<_> = items.iter().filter_map(Json::as_str).collect();
                let shown = match known == Some(value) {
                    true => items.join(" "),
                    false => secret::mask_args(&items).join(" "),
                };
                lines.push(format!("{key} = {shown}"));
            }
            Json::String(text) if key.to_ascii_lowercase().ends_with("url") => {
                lines.push(format!("{key} = {}", secret::mask_url(text)));
            }
            Json::String(text) => lines.push(format!("{key} = {}", secret::mask(text))),
            _ => lines.push(format!("{key} = (hidden)")),
        }
    }
    lines
}

/// One machine as seen at one moment.
pub struct Machine {
    pub probe: Probe,
    pub places: Places,
    nodes: BTreeMap<String, Node>,
}

/// A slot's content, and what is needed to replace it.
pub struct Look {
    pub held: Option<Held>,
    /// The file or folder itself.
    pub path: String,
    pub node: Node,
    /// The server's entry with the user's own keys.
    pub whole: Option<Entry>,
}

impl Machine {
    pub fn new(probe: Probe) -> Result<Self, String> {
        let places = Places::new(probe.vars.clone()).ok_or("the home folder is unknown")?;
        Ok(Self {
            probe,
            places,
            nodes: BTreeMap::new(),
        })
    }

    pub async fn read(
        &mut self,
        target: &Target,
        paths: impl IntoIterator<Item = (String, Want)>,
    ) -> Result<(), String> {
        // One path may be needed by many slots.
        let paths: BTreeMap<_, _> = paths.into_iter().collect();
        let paths: Vec<_> = paths.into_iter().collect();
        let nodes = target.read(&paths).await?;
        self.nodes
            .extend(paths.into_iter().map(|(p, _)| p).zip(nodes));
        Ok(())
    }

    pub fn node(&self, path: &str) -> &Node {
        &self.nodes[path]
    }

    /// The text of a file. `None` if there is no file.
    pub fn text(&self, path: &str) -> Result<Option<&str>, String> {
        match &self.node(path).content {
            Content::Missing => Ok(None),
            Content::File(bytes) => {
                let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8 text")?;
                Ok(Some(text))
            }
            Content::Unreadable(why) => Err(why.clone()),
            Content::Folder | Content::Tree(_) => Err("a folder, not a file".into()),
        }
    }

    /// What has to be read before [`Self::look`].
    pub fn needs(&self, slot: &Slot) -> Vec<(String, Want)> {
        let skill = |name: &Name| format!("{}/{}", self.places.skills(), name.as_str());
        match slot {
            Slot::Skill(name) => vec![
                (skill(name), Want::Tree),
                (format!("{}/{MARKER}", skill(name)), Want::File),
            ],
            Slot::Link(kind, name) => vec![
                (self.link(*kind, name), Want::Tree),
                (skill(name), Want::Tree),
            ],
            Slot::Server(kind, _) => {
                let want = match kind {
                    HarnessKind::ClaudeCode => Want::Servers,
                    _ => Want::File,
                };
                self.places
                    .servers(*kind)
                    .into_iter()
                    .map(|p| (p, want))
                    .collect()
            }
            Slot::Block(path) => vec![(path.clone(), Want::File)],
        }
    }

    pub fn link(&self, kind: HarnessKind, name: &Name) -> String {
        let dir = self.places.skill_links(kind);
        format!(
            "{}/{}",
            dir.unwrap_or_else(|| self.places.skills()),
            name.as_str()
        )
    }

    pub fn look(&self, slot: &Slot) -> Result<Look, (String, String)> {
        let path = match slot {
            Slot::Skill(name) => format!("{}/{}", self.places.skills(), name.as_str()),
            Slot::Link(kind, name) => self.link(*kind, name),
            Slot::Server(kind, name) => self.server_file(*kind, name)?,
            Slot::Block(path) => path.clone(),
        };
        let bad = |why: String| (path.clone(), why);
        let node = self.node(&path).clone();
        let mut whole = None;
        let held = match slot {
            Slot::Skill(_) => match &node.content {
                Content::Missing if node.link.is_none() => None,
                Content::Tree(tree) => Some(Held::Tree(tree.clone())),
                Content::Unreadable(why) => return Err(bad(why.clone())),
                _ => Some(Held::Other("not a folder".into())),
            },
            Slot::Link(_, name) => {
                let skill = self.node(&format!("{}/{}", self.places.skills(), name.as_str()));
                match &node.link {
                    Some(_) if node.real == skill.real => Some(Held::Link),
                    Some(_) => Some(Held::Other(format!(
                        "link to {}",
                        self.places.show(&node.real)
                    ))),
                    None if node.content == Content::Missing => None,
                    None => Some(Held::Other("a folder of its own".into())),
                }
            }
            Slot::Server(kind, name) => {
                let text = self.text(&path).map_err(bad)?.unwrap_or_default();
                let mut servers = self.table(*kind, text).servers(text).map_err(bad)?;
                whole = servers.remove(name.as_str());
                whole
                    .clone()
                    .map(|entry| Held::Server(mcp::normal(*kind, entry)))
            }
            Slot::Block(_) => {
                let text = self.text(&path).map_err(bad)?.unwrap_or_default();
                let block = MARKDOWN.get(text).map_err(bad)?;
                block.map(|text| Held::Text(text.into()))
            }
        };
        Ok(Look {
            held,
            path,
            node,
            whole,
        })
    }

    /// The file's old text and what it becomes with `want` in the slot. `None` for slots
    /// that are not a part of a file hush edits.
    pub fn try_edit(
        &self,
        slot: &Slot,
        look: &Look,
        want: Option<&Held>,
    ) -> Result<Option<(String, String)>, String> {
        let old = match &look.node.content {
            Content::File(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            _ => String::new(),
        };
        let new = match (slot, want) {
            // It has to do that itself.
            (Slot::Server(HarnessKind::ClaudeCode, _), _) => return Ok(None),
            (Slot::Server(kind, name), Some(Held::Server(entry))) => {
                self.table(*kind, &old)
                    .set(&old, name.as_str(), Some(entry))?
            }
            (Slot::Server(kind, name), _) => {
                self.table(*kind, &old).set(&old, name.as_str(), None)?
            }
            (Slot::Block(_), Some(Held::Text(text))) => MARKDOWN.set(&old, Some(text))?,
            (Slot::Block(_), _) => MARKDOWN.set(&old, None)?,
            (Slot::Skill(_) | Slot::Link(..), _) => return Ok(None),
        };
        Ok(Some((old, new)))
    }

    pub fn table(&self, kind: HarnessKind, text: &str) -> Table {
        let binary = self.probe.binaries.get(&kind);
        Table::new(kind, text, binary.and_then(|b| version_in(&b.version)))
    }

    /// The file that has the server, else one that has any, else one that exists.
    fn server_file(&self, kind: HarnessKind, name: &Name) -> Result<String, (String, String)> {
        let files = self.places.servers(kind);
        let mut best = (0, files.last().cloned().unwrap_or_default());
        for file in &files {
            let bad = |why| (file.clone(), why);
            let Some(text) = self.text(file).map_err(bad)? else {
                continue;
            };
            let servers = self.table(kind, text).servers(text).map_err(bad)?;
            let rank = match servers.contains_key(name.as_str()) {
                true => 3,
                false => 1 + u8::from(!servers.is_empty()),
            };
            if rank > best.0 {
                best = (rank, file.clone());
            }
        }
        Ok(best.1)
    }
}
