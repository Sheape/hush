use futures_util::{FutureExt as _, future::Shared};
use gpui_kit::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeMap, io::Write as _, path::PathBuf};

#[derive(Default)]
pub struct Prefs {
    values: BTreeMap<String, Value>,
    file: Option<PathBuf>,
    saving: Option<Shared<Task<()>>>,
}

impl Global for Prefs {}

impl Prefs {
    pub fn load(file: PathBuf) -> Self {
        let values = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            values,
            file: Some(file),
            saving: None,
        }
    }

    pub fn get<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        let value = self.values.get(key);
        value
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }
}

pub fn default_file() -> PathBuf {
    hush_net::local::data_dir().join("app.json")
}

pub(crate) fn init(prefs: Prefs, cx: &mut App) {
    cx.set_global(prefs);
    cx.on_app_quit(|cx| flush(cx)).detach();
}

pub(crate) fn flush(cx: &App) -> Task<()> {
    let Some(write) = cx.global::<Prefs>().saving.clone() else {
        return Task::ready(());
    };
    cx.background_spawn(write)
}

pub fn get<T: DeserializeOwned + Default>(key: &str, cx: &App) -> T {
    cx.global::<Prefs>().get(key)
}

pub fn set<T: Serialize>(key: &str, value: &T, cx: &mut App) {
    let value = serde_json::to_value(value).expect("preferences are plain data");
    let executor = cx.background_executor().clone();
    let prefs = cx.global_mut::<Prefs>();
    if prefs.values.get(key) == Some(&value) {
        return;
    }
    prefs.values.insert(key.into(), value);
    let Some(file) = prefs.file.clone() else {
        return;
    };
    let json = serde_json::to_vec_pretty(&prefs.values).expect("string keys");
    let previous = prefs.saving.take();
    let saving = executor.spawn(async move {
        if let Some(previous) = previous {
            previous.await;
        }
        if let Err(error) = write(&file, &json) {
            tracing::warn!("cannot save {}: {error}", file.display());
        }
    });
    prefs.saving = Some(saving.shared());
}

fn write(file: &std::path::Path, json: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension(format!("{}.new", uuid::Uuid::now_v7()));
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.write(true).create_new(true).open(&temporary)?;
    out.write_all(json)
        .and_then(|()| out.sync_all())
        .and_then(|()| std::fs::rename(&temporary, file))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
}
