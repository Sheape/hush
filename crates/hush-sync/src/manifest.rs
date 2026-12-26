//! `fleet.toml`: what every machine should have.

use crate::secret;
use hush_core::{fleet::Os, harness::HarnessKind};
use serde::{Deserialize, Deserializer, de};
use std::{collections::BTreeMap, fmt, str::FromStr};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(rename = "version")]
    _format: Format,
    #[serde(default)]
    pub machines: BTreeMap<String, Machine>,
    #[serde(default, deserialize_with = "by_harness")]
    pub harness: BTreeMap<HarnessKind, Harness>,
    pub instructions: Option<Instructions>,
    #[serde(default)]
    pub skills: Skills,
    #[serde(default)]
    pub mcp: BTreeMap<Name, Server>,
    #[serde(default)]
    pub tool: BTreeMap<Name, Tool>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", line.map(|l| format!("line {l}: ")).unwrap_or_default())]
pub struct ManifestError {
    pub line: Option<usize>,
    pub message: String,
}

impl Manifest {
    pub fn parse(toml: &str) -> Result<Self, ManifestError> {
        toml_edit::de::from_str(toml).map_err(|e| ManifestError {
            line: e.span().map(|s| crate::edit::line_at(toml, s.start)),
            message: e.message().trim().to_string(),
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(try_from = "i64")]
struct Format;

impl TryFrom<i64> for Format {
    type Error = String;
    fn try_from(version: i64) -> Result<Self, String> {
        match version {
            1 => Ok(Self),
            v => Err(format!("version {v} needs a newer hush; this one reads 1")),
        }
    }
}

/// Facts about a machine that only the user knows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A server, skill or tool name. It ends up in file names, config keys and argv.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Name(String);

impl Name {
    pub fn new(name: &str) -> Option<Self> {
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
        (name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name.len() <= 64
            && name.bytes().all(ok))
        .then(|| Self(name.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Name {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        Self::new(&name).ok_or_else(|| {
            format!("`{name}` is not a usable name: letters, digits, `.`, `_` and `-` only")
        })
    }
}

fn harness(name: &str) -> Result<HarnessKind, String> {
    HarnessKind::ALL
        .into_iter()
        .find(|k| k.binary() == name || k.slug() == name)
        .ok_or_else(|| {
            let known = HarnessKind::ALL.map(HarnessKind::binary).join(", ");
            format!("unknown harness `{name}`; known are {known}")
        })
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
struct HarnessName(HarnessKind);

impl TryFrom<String> for HarnessName {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        harness(&name).map(Self)
    }
}

fn by_harness<'de, D: Deserializer<'de>>(
    from: D,
) -> Result<BTreeMap<HarnessKind, Harness>, D::Error> {
    struct Visitor;
    impl<'de> de::Visitor<'de> for Visitor {
        type Value = BTreeMap<HarnessKind, Harness>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a table per harness")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut all = BTreeMap::new();
            while let Some((HarnessName(kind), spec)) = map.next_entry()? {
                if all.insert(kind, spec).is_some() {
                    let name = kind.binary();
                    return Err(de::Error::custom(format!("harness `{name}` appears twice")));
                }
            }
            Ok(all)
        }
    }
    from.deserialize_map(Visitor)
}

/// One machine, a group of them, or all.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
// Ordered from general to specific, so that overrides apply in that order.
pub enum Selector {
    Any,
    Os(String),
    Tag(String),
    Machine(String),
}

impl FromStr for Selector {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.split_once(':') {
            _ if s == "*" => Ok(Self::Any),
            Some(("os", os @ ("macos" | "linux"))) => Ok(Self::Os(os.into())),
            Some(("os", os)) => Err(format!("unknown system `{os}`; known are macos and linux")),
            Some(("tag", tag)) if !tag.is_empty() => Ok(Self::Tag(tag.into())),
            None if !s.is_empty() && !s.starts_with('!') => Ok(Self::Machine(s.into())),
            _ => Err(format!(
                "`{s}` is not a target; use `*`, a machine name, `os:macos`, `os:linux` or `tag:NAME`"
            )),
        }
    }
}

impl TryFrom<String> for Selector {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

/// `["tag:dev", "!nuc"]`: matched by any plain entry and by no `!` entry. With only
/// `!` entries, every other machine matches.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct Targets {
    only: Vec<Selector>,
    not: Vec<Selector>,
}

impl Default for Targets {
    fn default() -> Self {
        Self {
            only: vec![Selector::Any],
            not: vec![],
        }
    }
}

impl TryFrom<Vec<String>> for Targets {
    type Error = String;
    fn try_from(entries: Vec<String>) -> Result<Self, String> {
        let (mut only, mut not) = (vec![], vec![]);
        for entry in &entries {
            match entry.strip_prefix('!') {
                Some(rest) => not.push(rest.parse()?),
                None => only.push(entry.parse()?),
            }
        }
        if only.is_empty() && !not.is_empty() {
            only.push(Selector::Any);
        }
        Ok(Self { only, not })
    }
}

/// How the manifest sees one machine.
pub struct Subject<'a> {
    pub name: &'a str,
    pub os: Os,
    pub tags: &'a [String],
}

impl Subject<'_> {
    pub fn os_name(&self) -> &'static str {
        match self.os {
            Os::MacOs => "macos",
            Os::Linux => "linux",
        }
    }
    fn is(&self, selector: &Selector) -> bool {
        match selector {
            Selector::Any => true,
            Selector::Os(os) => os == self.os_name(),
            Selector::Tag(tag) => self.tags.contains(tag),
            Selector::Machine(name) => name == self.name,
        }
    }
    pub fn matches(&self, targets: &Targets) -> bool {
        targets.only.iter().any(|s| self.is(s)) && !targets.not.iter().any(|s| self.is(s))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct Harnesses(Option<Vec<HarnessKind>>);

impl TryFrom<Vec<String>> for Harnesses {
    type Error = String;
    fn try_from(names: Vec<String>) -> Result<Self, String> {
        if names.iter().any(|n| n == "*") {
            return Ok(Self(None));
        }
        let kinds: Result<_, _> = names.iter().map(|n| harness(n)).collect();
        Ok(Self(Some(kinds?)))
    }
}

impl Harnesses {
    pub fn contains(&self, kind: HarnessKind) -> bool {
        self.0.as_ref().is_none_or(|only| only.contains(&kind))
    }

    /// Those the manifest asks for by name.
    pub fn named(&self) -> &[HarnessKind] {
        self.0.as_deref().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Harness {
    /// Unset only reports what is there.
    pub version: Option<Version>,
    /// Used when the harness is missing. An installed one is always updated with the
    /// tool that installed it.
    pub installer: Option<Installer>,
    #[serde(default)]
    pub targets: Targets,
    #[serde(default)]
    on: BTreeMap<Selector, HarnessOverride>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessOverride {
    version: Option<Version>,
    installer: Option<Installer>,
}

impl Harness {
    pub fn on(&self, machine: &Subject) -> (Option<Version>, Option<Installer>) {
        let mut found = (self.version.clone(), self.installer);
        for (_, over) in self.on.iter().filter(|(s, _)| machine.is(s)) {
            found.0 = over.version.clone().or(found.0);
            found.1 = over.installer.or(found.1);
        }
        found
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Version {
    Latest,
    Exact(String),
}

impl TryFrom<String> for Version {
    type Error = String;
    fn try_from(v: String) -> Result<Self, String> {
        // It becomes part of a command line.
        let ok = |b: u8| b.is_ascii_alphanumeric() || b".+-".contains(&b);
        match v.as_str() {
            "latest" => Ok(Self::Latest),
            _ if v.starts_with(|c: char| c.is_ascii_digit()) && v.bytes().all(ok) => {
                Ok(Self::Exact(v))
            }
            _ => Err(format!(
                "`{v}` is neither `latest` nor a version like 1.2.3"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Installer {
    Brew,
    Npm,
    Mise,
    Uv,
    VitePlus,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instructions {
    /// Relative to the manifest.
    pub file: String,
    #[serde(default)]
    pub harnesses: Harnesses,
    #[serde(default)]
    pub targets: Targets,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skills {
    /// Names of folders in `skills/` beside the manifest, or `*`.
    #[serde(default)]
    include: Vec<String>,
    #[serde(default, rename = "override")]
    overrides: BTreeMap<Name, SkillOverride>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillOverride {
    targets: Targets,
}

impl Skills {
    pub fn any(&self) -> bool {
        !self.include.is_empty()
    }
    /// Named skills must exist; `*` takes whatever is there.
    pub fn named(&self) -> impl Iterator<Item = &str> {
        let include = self.include.iter().map(String::as_str);
        include
            .filter(|n| *n != "*")
            .chain(self.overrides.keys().map(Name::as_str))
    }
    pub fn includes(&self, skill: &Name) -> bool {
        self.include.iter().any(|n| n == "*" || n == skill.as_str())
    }
    pub fn wants(&self, skill: &Name, machine: &Subject) -> bool {
        self.includes(skill)
            && self
                .overrides
                .get(skill)
                .is_none_or(|o| machine.matches(&o.targets))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawServer")]
pub struct Server {
    base: Transport,
    pub harnesses: Harnesses,
    pub targets: Targets,
    on: Vec<(Selector, Transport)>,
}

impl Server {
    /// On any machine.
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        let all = self.on.iter().map(|(_, t)| t).chain([&self.base]);
        all.flat_map(Transport::secrets)
    }
    pub fn on(&self, machine: &Subject) -> &Transport {
        let last = self.on.iter().rev().find(|(s, _)| machine.is(s));
        last.map_or(&self.base, |(_, t)| t)
    }
}

/// How to reach an MCP server, before any harness's spelling of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, Value>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, Value>,
    },
}

/// An environment variable's or header's value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawValue")]
pub enum Value {
    Plain(String),
    /// The name of a variable each machine sets for itself.
    Secret(String),
    /// The same, after the word `Bearer`.
    Bearer(String),
}

impl Transport {
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        let (Self::Stdio { env: values, .. }
        | Self::Http {
            headers: values, ..
        }) = self;
        values.values().filter_map(|v| match v {
            Value::Plain(_) => None,
            Value::Secret(name) | Value::Bearer(name) => Some(name.as_str()),
        })
    }
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected text, { secret = \"NAME\" } or { bearer = \"NAME\" }"
)]
enum RawValue {
    Plain(String),
    Secret(SecretName),
    Bearer(BearerName),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretName {
    secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BearerName {
    bearer: String,
}

impl TryFrom<RawValue> for Value {
    type Error = String;
    fn try_from(raw: RawValue) -> Result<Self, String> {
        let name = |n: String| match secret::is_variable(&n) {
            true => Ok(n),
            // Not repeated: it may well be the secret itself.
            false => Err("a secret is given by the name of a variable, like TRACKER_TOKEN"),
        };
        Ok(match raw {
            RawValue::Plain(text) => Self::Plain(literal(text)?),
            RawValue::Secret(s) => Self::Secret(name(s.secret)?),
            RawValue::Bearer(b) => Self::Bearer(name(b.bearer)?),
        })
    }
}

/// Text copied into config files as it stands.
fn literal(text: String) -> Result<String, String> {
    if secret::looks_like_key(&text) {
        // The value is not repeated: errors end up in logs.
        return Err(
            "this looks like a key; write { secret = \"NAME\" } in `env` or `headers` \
             and set NAME on each machine"
                .into(),
        );
    }
    if text.contains("${") || text.contains("{env:") || text.contains("{file:") {
        return Err("harnesses expand variables differently; \
             write { secret = \"NAME\" } in `env` or `headers`"
            .into());
    }
    Ok(text)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
struct Literal(String);

impl TryFrom<String> for Literal {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        literal(text).map(Self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    command: Option<Literal>,
    args: Option<Vec<Literal>>,
    env: Option<BTreeMap<String, Value>>,
    url: Option<Literal>,
    headers: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    harnesses: Harnesses,
    #[serde(default)]
    targets: Targets,
    #[serde(default)]
    on: BTreeMap<Selector, RawOverride>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOverride {
    command: Option<Literal>,
    args: Option<Vec<Literal>>,
    env: Option<BTreeMap<String, Value>>,
    url: Option<Literal>,
    headers: Option<BTreeMap<String, Value>>,
}

impl RawOverride {
    /// Fields replace whole. Naming the other kind of transport drops the first one.
    fn over(self, base: &Self) -> Self {
        let base = base.clone();
        let (stdio, http) = (self.url.is_none(), self.command.is_none());
        Self {
            command: self.command.or(base.command.filter(|_| stdio)),
            args: self.args.or(base.args.filter(|_| stdio)),
            env: self.env.or(base.env.filter(|_| stdio)),
            url: self.url.or(base.url.filter(|_| http)),
            headers: self.headers.or(base.headers.filter(|_| http)),
        }
    }

    fn build(self) -> Result<Transport, String> {
        match (self.command, self.url) {
            (Some(_), None) if self.headers.is_some() => {
                Err("`headers` belong to a server with `url`; this one has `command`".into())
            }
            (None, Some(_)) if self.args.is_some() || self.env.is_some() => {
                Err("`args` and `env` belong to a server with `command`; this one has `url`".into())
            }
            (Some(Literal(command)), None) => Ok(Transport::Stdio {
                command,
                args: self.args.into_iter().flatten().map(|a| a.0).collect(),
                env: self.env.unwrap_or_default(),
            }),
            (None, Some(Literal(url))) if secret::url_has_login(&url) => Err(
                "`url` holds a login or key; put it in `headers` as { secret = \"NAME\" }".into(),
            ),
            (None, Some(Literal(url))) if url.contains("://") => Ok(Transport::Http {
                url,
                headers: self.headers.unwrap_or_default(),
            }),
            (None, Some(_)) => Err("`url` has no scheme such as https://".into()),
            _ => Err("a server needs either `command` or `url`".into()),
        }
    }
}

impl TryFrom<RawServer> for Server {
    type Error = String;
    fn try_from(raw: RawServer) -> Result<Self, String> {
        let base = RawOverride {
            command: raw.command,
            args: raw.args,
            env: raw.env,
            url: raw.url,
            headers: raw.headers,
        };
        // The selectors come general first. Each one starts from the plain server.
        let on = raw.on.into_iter();
        Ok(Self {
            on: on
                .map(|(s, o)| Ok((s, o.over(&base).build()?)))
                .collect::<Result<_, String>>()?,
            base: base.build()?,
            harnesses: raw.harnesses,
            targets: raw.targets,
        })
    }
}

/// Any other command line tool.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    /// Prints the version. Failure means the tool is missing.
    pub check: String,
    /// Any version will do when unset. `14.1` accepts 14.1.1.
    pub version: Option<String>,
    pub install: Commands,
    /// Defaults to `install`.
    pub update: Option<Commands>,
    #[serde(default)]
    pub targets: Targets,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(
    untagged,
    expecting = "expected a command, or { macos = \"...\", linux = \"...\" }"
)]
pub enum Commands {
    Same(String),
    PerOs(PerOs),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerOs {
    macos: Option<String>,
    linux: Option<String>,
}

impl Commands {
    pub fn on(&self, os: Os) -> Option<&str> {
        match (self, os) {
            (Self::Same(command), _) => Some(command),
            (Self::PerOs(per), Os::MacOs) => per.macos.as_deref(),
            (Self::PerOs(per), Os::Linux) => per.linux.as_deref(),
        }
    }
}
