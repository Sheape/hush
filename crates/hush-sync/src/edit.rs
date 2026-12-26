//! Changing single entries inside other programs' files. Everything outside the entry
//! keeps its bytes: comments, order, spacing and keys hush does not know.

use jsonc_parser::{
    ParseOptions,
    cst::{CstInputValue, CstObject, CstRootNode},
};
use serde_json::{Map, Value};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike};

pub type Entry = Map<String, Value>;

pub fn line_at(text: &str, offset: usize) -> usize {
    text[..text.floor_char_boundary(offset)]
        .matches('\n')
        .count()
        + 1
}

/// A file made of nested tables, holding named entries under a path of keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Toml,
}

impl Format {
    pub fn parse(self, text: &str) -> Result<Value, String> {
        match self {
            _ if text.trim().is_empty() => Ok(Value::Object(Map::new())),
            Self::Json => {
                let value = json_root(text)?.to_serde_value();
                value.ok_or_else(|| "no JSON value in it".into())
            }
            Self::Toml => toml_edit::de::from_str(text).map_err(|e| toml_error(text, &e.into())),
        }
    }

    /// The table at `path`, if there is one.
    pub fn entries(self, text: &str, path: &[&str]) -> Result<Entry, String> {
        let mut value = self.parse(text)?;
        for key in path {
            value = value.get_mut(key).map(Value::take).unwrap_or_default();
        }
        match value {
            Value::Object(entries) => Ok(entries),
            Value::Null => Ok(Map::new()),
            _ => Err(format!("`{}` is not a table", path.join("."))),
        }
    }

    /// Make the entry `name` under `path` hold `want`, or remove it. Of an entry that
    /// exists, only the keys in `managed` are touched.
    pub fn set(
        self,
        text: &str,
        path: &[&str],
        name: &str,
        want: Option<&Entry>,
        managed: &[&str],
    ) -> Result<String, String> {
        let before = self.parse(text)?;
        let edited = match self {
            Self::Json => json_set(text, path, name, want, managed)?,
            Self::Toml => toml_set(text, path, name, want, managed)?,
        };
        // Duplicate keys and other oddities can make an edit miss its mark.
        let mut expected = before;
        plain_set(&mut expected, path, name, want, managed);
        let mut found = self.parse(&edited)?;
        for value in [&mut expected, &mut found] {
            drop_empty(value, path);
        }
        match expected == found {
            true => Ok(edited),
            false => Err(format!(
                "`{name}` cannot be edited without disturbing the rest"
            )),
        }
    }
}

/// The same edit on a plain value, to check the careful one against.
fn plain_set(root: &mut Value, path: &[&str], name: &str, want: Option<&Entry>, managed: &[&str]) {
    let mut at = root;
    for key in path {
        if !at[key].is_object() {
            at[key] = Value::Object(Map::new());
        }
        at = &mut at[key];
    }
    let Some(entries) = at.as_object_mut() else {
        return;
    };
    let Some(want) = want else {
        entries.remove(name);
        return;
    };
    let entry = entries.entry(name).or_insert_with(|| Map::new().into());
    if let Some(entry) = entry.as_object_mut() {
        entry.retain(|k, _| !managed.contains(&k.as_str()) || want.contains_key(k));
        entry.extend(want.clone());
    }
}

/// Whether an empty table is written out does not matter.
fn drop_empty(value: &mut Value, path: &[&str]) {
    let (Some((first, rest)), Some(map)) = (path.split_first(), value.as_object_mut()) else {
        return;
    };
    if let Some(inner) = map.get_mut(*first) {
        drop_empty(inner, rest);
        if inner.as_object().is_some_and(Map::is_empty) {
            map.remove(*first);
        }
    }
}

/// Plain JSON, plus the comments and trailing commas that the harnesses accept.
const JSONC: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_trailing_commas: true,
    allow_loose_object_property_names: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

fn json_root(text: &str) -> Result<CstRootNode, String> {
    CstRootNode::parse(text, &JSONC).map_err(|e| format!("line {}: {}", e.line_display(), e.kind()))
}

fn json_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(n.to_string()),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(a) => CstInputValue::Array(a.iter().map(json_input).collect()),
        Value::Object(o) => {
            CstInputValue::Object(o.iter().map(|(k, v)| (k.clone(), json_input(v))).collect())
        }
    }
}

fn json_set(
    text: &str,
    path: &[&str],
    name: &str,
    want: Option<&Entry>,
    managed: &[&str],
) -> Result<String, String> {
    let root = json_root(if text.trim().is_empty() { "{}\n" } else { text })?;
    let mut at = root.object_value().ok_or("not a JSON object")?;
    for key in path {
        at = match (at.object_value(key), want) {
            (Some(inner), _) => inner,
            (None, None) => return Ok(text.into()),
            (None, Some(_)) => at
                .object_value_or_create(key)
                .ok_or_else(|| format!("`{key}` is not an object"))?,
        };
    }
    match (at.object_value(name), want) {
        (Some(entry), Some(want)) => json_merge(&entry, want, &|k| managed.contains(&k)),
        (None, Some(want)) => {
            at.append(name, json_input(&Value::Object(want.clone())));
        }
        (_, None) => {
            if let Some(entry) = at.get(name) {
                entry.remove();
            }
        }
    }
    Ok(root.to_string())
}

fn json_merge(object: &CstObject, want: &Entry, managed: &dyn Fn(&str) -> bool) {
    for prop in object.properties() {
        let name = prop.decoded_name().unwrap_or_default();
        if managed(&name) && !want.contains_key(&name) {
            prop.remove();
        }
    }
    for (key, value) in want {
        let Some(prop) = object.get(key) else {
            object.append(key, json_input(value));
            continue;
        };
        match (prop.object_value(), value) {
            (Some(inner), Value::Object(want)) => json_merge(&inner, want, &|_| true),
            _ if prop.to_serde_value().as_ref() == Some(value) => {}
            _ => prop.set_value(json_input(value)),
        }
    }
}

fn toml_error(text: &str, error: &toml_edit::TomlError) -> String {
    let line = error.span().map_or(1, |s| line_at(text, s.start));
    format!("line {line}: {}", error.message().trim())
}

fn toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::String(s) => s.as_str().into(),
        Value::Bool(b) => (*b).into(),
        Value::Array(a) => {
            let items: Result<toml_edit::Array, _> = a.iter().map(toml_value).collect();
            items?.into()
        }
        Value::Object(o) => {
            let mut table = InlineTable::new();
            for (key, value) in o {
                table.insert(key, toml_value(value)?);
            }
            table.into()
        }
        Value::Null | Value::Number(_) => {
            return Err("a value that hush does not write to TOML".into());
        }
    })
}

fn toml_set(
    text: &str,
    path: &[&str],
    name: &str,
    want: Option<&Entry>,
    managed: &[&str],
) -> Result<String, String> {
    // toml_edit writes every line it adds with \n.
    let crlf = text.contains("\r\n");
    let unix = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.into()
    };
    let mut doc: DocumentMut = unix.parse().map_err(|e| toml_error(&unix, &e))?;
    if doc.to_string().trim_end() != unix.trim_end() {
        return Err("it cannot be edited without being reformatted".into());
    }
    let first = doc.as_table().is_empty();
    let mut at: &mut dyn TableLike = doc.as_table_mut();
    for key in path {
        if !at.contains_key(key) {
            if want.is_none() {
                return Ok(text.into());
            }
            let mut table = Table::new();
            table.set_implicit(true);
            at.insert(key, Item::Table(table));
        }
        let inner = at.get_mut(key).and_then(Item::as_table_like_mut);
        at = inner.ok_or_else(|| format!("`{key}` is not a table"))?;
    }
    let inline = at.iter().any(|(_, item)| item.is_inline_table());
    match (at.get_mut(name), want) {
        (Some(entry), Some(want)) => {
            let entry = entry.as_table_like_mut();
            let entry = entry.ok_or_else(|| format!("`{name}` is not a table"))?;
            toml_merge(entry, want, &|k| managed.contains(&k))?;
        }
        (None, Some(want)) if inline => {
            let value = toml_value(&Value::Object(want.clone()))?;
            at.insert(name, Item::Value(value));
        }
        (None, Some(want)) => {
            let mut table = Table::new();
            for (key, value) in want {
                table.insert(key, Item::Value(toml_value(value)?));
            }
            if !first {
                table.decor_mut().set_prefix("\n");
            }
            at.insert(name, Item::Table(table));
        }
        (Some(_), None) => {
            if let Some(Item::Table(gone)) = at.remove(name) {
                keep_comments(&mut doc, &gone);
            }
        }
        (None, None) => return Ok(text.into()),
    }
    let edited = doc.to_string();
    Ok(if crlf {
        edited.replace('\n', "\r\n")
    } else {
        edited
    })
}

/// Comments above a table go with it, but not those a blank line sets apart: they head a
/// section, or belong to nothing. They move to what comes next.
fn keep_comments(doc: &mut DocumentMut, gone: &Table) {
    let above = |table: &Table| {
        let prefix = table.decor().prefix().and_then(|p| p.as_str());
        prefix.unwrap_or_default().to_owned()
    };
    let mut kept = above(gone);
    kept.truncate(kept.rfind("\n\n").map_or(0, |at| at + 1));
    if kept.trim().is_empty() {
        return;
    }
    let mut next = None;
    each_table(doc.as_item_mut(), &mut |table| {
        let at = table.position().filter(|at| Some(*at) > gone.position());
        next = next.into_iter().chain(at).min();
    });
    match next {
        Some(next) => each_table(doc.as_item_mut(), &mut |table| {
            if table.position() == Some(next) {
                let prefix = format!("{kept}{}", above(table));
                table.decor_mut().set_prefix(prefix);
            }
        }),
        None => {
            let trailing = doc.trailing().as_str().unwrap_or_default();
            doc.set_trailing(format!("{kept}{trailing}"));
        }
    }
}

fn each_table(item: &mut Item, visit: &mut dyn FnMut(&mut Table)) {
    match item {
        Item::Table(table) => {
            visit(table);
            table
                .iter_mut()
                .for_each(|(_, item)| each_table(item, visit));
        }
        Item::ArrayOfTables(tables) => {
            for table in tables.iter_mut() {
                visit(table);
                table
                    .iter_mut()
                    .for_each(|(_, item)| each_table(item, visit));
            }
        }
        _ => {}
    }
}

fn toml_merge(
    table: &mut dyn TableLike,
    want: &Entry,
    managed: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    let gone: Vec<String> = table
        .iter()
        .map(|(k, _)| k.to_owned())
        .filter(|k| managed(k) && !want.contains_key(k))
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, value) in want {
        match (table.get_mut(key), value) {
            (Some(item), Value::Object(want)) if item.is_table_like() => {
                let inner = item.as_table_like_mut().expect("checked");
                toml_merge(inner, want, &|_| true)?;
            }
            (Some(Item::Value(old)), _) => {
                let mut new = toml_value(value)?;
                // The decor holds a comment at the end of the line.
                *new.decor_mut() = old.decor().clone();
                let shown = |v: &toml_edit::Value| v.clone().decorated("", "").to_string();
                if !toml_equal(old, value) && shown(old) != shown(&new) {
                    *old = new;
                }
            }
            _ => {
                table.insert(key, Item::Value(toml_value(value)?));
            }
        }
    }
    Ok(())
}

fn toml_equal(old: &toml_edit::Value, want: &Value) -> bool {
    match (old, want) {
        (toml_edit::Value::String(s), Value::String(w)) => s.value() == w,
        (toml_edit::Value::Boolean(b), Value::Bool(w)) => b.value() == w,
        (toml_edit::Value::Array(a), Value::Array(w)) => {
            a.len() == w.len() && a.iter().zip(w).all(|(a, w)| toml_equal(a, w))
        }
        _ => false,
    }
}

/// Lines between two markers. The rest of the file is the user's.
#[derive(Debug, Clone, Copy)]
pub struct Block {
    begin: &'static str,
    end: &'static str,
}

pub const MARKDOWN: Block = Block {
    begin: "<!-- hush:begin id=global -->",
    end: "<!-- hush:end id=global -->",
};

pub const YAML: Block = Block {
    begin: "# hush:begin",
    end: "# hush:end",
};

impl Block {
    /// Byte range of the block with its markers, and of the text inside.
    fn find(&self, text: &str) -> Result<Option<[std::ops::Range<usize>; 2]>, String> {
        let mut at = 0;
        let (mut begins, mut ends) = (vec![], vec![]);
        for line in text.split_inclusive('\n') {
            let next = at + line.len();
            match line.trim_end() {
                l if l == self.begin => begins.push(at..next),
                l if l == self.end => ends.push(at..next),
                _ => {}
            }
            at = next;
        }
        match (&begins[..], &ends[..]) {
            ([], []) => Ok(None),
            ([b], [e]) if b.end <= e.start => Ok(Some([b.start..e.end, b.end..e.start])),
            _ => Err(format!(
                "a broken hush block, which needs one `{}` and then one `{}`",
                self.begin, self.end
            )),
        }
    }

    pub fn get<'a>(&self, text: &'a str) -> Result<Option<&'a str>, String> {
        Ok(self.find(text)?.map(|[_, inside]| &text[inside]))
    }

    /// Everything but the block.
    pub fn outside(&self, text: &str) -> Result<String, String> {
        Ok(match self.find(text)? {
            Some([all, _]) => format!("{}{}", &text[..all.start], &text[all.end..]),
            None => text.into(),
        })
    }

    pub fn fits(&self, content: &str) -> bool {
        let marker = |l: &str| l.trim_end() == self.begin || l.trim_end() == self.end;
        !content.lines().any(marker)
    }

    /// A new block goes to the end, after a blank line that is removed with it.
    pub fn set(&self, text: &str, content: Option<&str>) -> Result<String, String> {
        let found = self.find(text)?;
        Ok(match (found, content) {
            (None, None) => text.into(),
            (Some([_, inside]), Some(content)) => {
                format!(
                    "{}{}{}",
                    &text[..inside.start],
                    lines(content),
                    &text[inside.end..]
                )
            }
            (Some([all, _]), None) => {
                let before = &text[..all.start];
                let before = match before.ends_with("\n\n") {
                    true => &before[..before.len() - 1],
                    false => before,
                };
                format!("{before}{}", &text[all.end..])
            }
            (None, Some(content)) => {
                let gap = match text {
                    "" => "",
                    t if t.ends_with('\n') => "\n",
                    _ => "\n\n",
                };
                let (begin, end) = (self.begin, self.end);
                format!("{text}{gap}{begin}\n{}{end}\n", lines(content))
            }
        })
    }
}

fn lines(content: &str) -> String {
    match content.is_empty() || content.ends_with('\n') {
        true => content.into(),
        false => format!("{content}\n"),
    }
}
