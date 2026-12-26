use crate::{
    edit::MARKDOWN,
    manifest::{Manifest, ManifestError, Name},
    tree::{Entry, Tree},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use hush_protocol::sync::{Configuration, Skill, SkillFile};
use std::{collections::BTreeMap, fs, path::Path};

pub const MANIFEST: &str = "fleet.toml";
pub const SKILLS: &str = "skills";

#[derive(Debug, Clone)]
pub struct Source {
    text: String,
    pub manifest: Manifest,
    pub(crate) instructions: Option<String>,
    pub(crate) skills: BTreeMap<Name, Tree>,
    pub(crate) broken: BTreeMap<Name, String>,
}

impl Source {
    pub fn load(dir: &Path) -> Result<Self, ManifestError> {
        let read = |name: &str| {
            fs::read_to_string(dir.join(name)).map_err(|e| error(format!("{name}: {e}")))
        };
        let text = read(MANIFEST)?;
        let manifest = Manifest::parse(&text)?;

        let instructions = manifest.instructions.as_ref();
        let instructions = instructions.map(|i| read(&i.file)).transpose()?;
        let (mut skills, mut broken) = (BTreeMap::new(), BTreeMap::new());
        if manifest.skills.any() {
            let folder = fs::read_dir(dir.join(SKILLS));
            let folder = folder.map_err(|e| error(format!("{SKILLS}: {e}")))?;
            for item in folder {
                let item = item.map_err(|e| error(format!("{SKILLS}: {e}")))?;
                let name = item.file_name().to_str().and_then(Name::new);
                let Some(name) = name.filter(|_| item.path().is_dir()) else {
                    continue;
                };
                match Tree::load(&item.path()) {
                    Ok(tree) => drop(skills.insert(name, tree)),
                    Err(e) => drop(broken.insert(name, e.to_string())),
                }
            }
        }
        Self::new(text, manifest, instructions, skills, broken)
    }

    fn new(
        text: String,
        manifest: Manifest,
        instructions: Option<String>,
        skills: BTreeMap<Name, Tree>,
        broken: BTreeMap<Name, String>,
    ) -> Result<Self, ManifestError> {
        if let (Some(wanted), Some(text)) = (&manifest.instructions, &instructions)
            && !MARKDOWN.fits(text)
        {
            let file = &wanted.file;
            return Err(error(format!("{file}: contains hush's own markers")));
        }
        let instructions = instructions.filter(|t| !t.trim().is_empty());
        let instructions = instructions.map(|t| format!("{}\n", t.trim_end()));
        let known = |name: &str| {
            let mut names = skills.keys().chain(broken.keys());
            names.any(|n| n.as_str() == name)
        };
        if let Some(name) = manifest.skills.named().find(|n| !known(n)) {
            return Err(error(format!("skill `{name}` is not in {SKILLS}/")));
        }
        Ok(Self {
            text,
            manifest,
            instructions,
            skills,
            broken,
        })
    }

    pub fn hand_over(&self) -> Result<Configuration, ManifestError> {
        let skills = self.skills.iter();
        let wanted = &self.manifest.skills;
        let named = |name: &Name| wanted.named().any(|n| n == name.as_str());
        let skills = skills.filter(|(name, _)| wanted.includes(name) || named(name));
        let whole = skills.map(|(name, tree)| Skill {
            name: name.as_str().into(),
            files: tree.iter().filter_map(file).collect(),
            problem: None,
        });
        let broken = self.broken.iter().map(|(name, why)| Skill {
            name: name.as_str().into(),
            files: vec![],
            problem: Some(why.clone()),
        });
        let wanted = self.manifest.instructions.as_ref();
        let configuration = Configuration {
            manifest: self.text.clone(),
            instructions: wanted.map(|_| self.instructions.clone().unwrap_or_default()),
            skills: whole.chain(broken).collect(),
        };
        check_size(&configuration)?;
        Ok(configuration)
    }

    pub fn receive(configuration: Configuration) -> Result<Self, ManifestError> {
        check_size(&configuration)?;
        let Configuration {
            manifest: text,
            instructions,
            skills: received,
        } = configuration;
        let manifest = Manifest::parse(&text)?;
        if let (Some(wanted), None) = (&manifest.instructions, &instructions) {
            return Err(error(format!("{} was not handed over", wanted.file)));
        }
        let (mut skills, mut broken) = (BTreeMap::new(), BTreeMap::new());
        for skill in received {
            let name = Name::try_from(skill.name).map_err(error)?;
            let shown = name.as_str().to_owned();
            let bad = |why| error(format!("skill `{shown}`: {why}"));
            if skills.contains_key(&name) || broken.contains_key(&name) {
                return Err(bad("there are two of that name".into()));
            }
            match skill.problem {
                Some(why) => drop(broken.insert(name, why)),
                None => drop(skills.insert(name, tree(skill.files).map_err(bad)?)),
            }
        }
        Self::new(text, manifest, instructions, skills, broken)
    }
}

fn error(message: String) -> ManifestError {
    ManifestError {
        line: None,
        message,
    }
}

fn file((path, entry): (&str, &Entry)) -> Option<SkillFile> {
    let Entry::File { bytes, executable } = entry else {
        return None;
    };
    Some(SkillFile {
        path: path.into(),
        base64: BASE64_STANDARD.encode(bytes),
        executable: *executable,
    })
}

fn tree(files: Vec<SkillFile>) -> Result<Tree, String> {
    let mut tree = Tree::default();
    for file in files {
        let path = file.path;
        if path.starts_with("./") {
            return Err(format!("{path:?} is not a plain path"));
        }
        if tree.get(&path).is_some() {
            return Err(format!("{path:?} is there twice"));
        }
        let bytes = BASE64_STANDARD.decode(file.base64);
        let bytes = bytes.map_err(|_| format!("{path:?} arrived damaged"))?;
        let executable = file.executable;
        tree.insert(&path, Entry::File { bytes, executable })?;
    }
    for (path, _) in tree.iter() {
        let mut folders = path.match_indices('/').map(|(at, _)| &path[..at]);
        if let Some(both) = folders.find(|folder| tree.get(folder).is_some()) {
            return Err(format!("{both:?} is both a file and a folder"));
        }
    }
    match tree.get("SKILL.md") {
        Some(_) => Ok(tree),
        None => Err("no SKILL.md in it".into()),
    }
}

const MAX_BYTES: usize = 8 << 20;

fn check_size(configuration: &Configuration) -> Result<(), ManifestError> {
    let text = |text: &String| 2 * text.len();
    let file = |f: &SkillFile| text(&f.path) + f.base64.len() / 4 * 3 + 64;
    let skill = |s: &Skill| {
        let files: usize = s.files.iter().map(file).sum();
        text(&s.name) + s.problem.as_ref().map_or(0, text) + files + 64
    };
    let skills: usize = configuration.skills.iter().map(skill).sum();
    let texts = text(&configuration.manifest) + configuration.instructions.as_ref().map_or(0, text);
    let total = texts + skills;
    if total <= MAX_BYTES {
        return Ok(());
    }
    let mb = |bytes: usize| bytes.div_ceil(1 << 20);
    let mut why = format!(
        "the configuration takes {} MB, and at most {} MB can be handed to other machines.",
        mb(total),
        mb(MAX_BYTES)
    );
    if let Some(largest) = configuration.skills.iter().max_by_key(|s| skill(s)) {
        let size = mb(skill(largest));
        why += &format!(" The largest skill is `{}` with {size} MB.", largest.name);
    }
    Err(error(why))
}
