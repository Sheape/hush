use crate::ui::Touch;
use gpui_kit::{App, AppContext as _, Global, Task};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

type Action = fn(Arc<Path>, &mut App) -> Task<Result<bool, String>>;

pub(crate) struct PageFiles {
    pub cache: PathBuf,
    pub open: Action,
    pub save: Action,
}

impl Global for PageFiles {}

impl Touch {
    pub fn page_files(cache: PathBuf, open: Action, save: Action, cx: &mut App) {
        let start = SystemTime::now();
        let root = cache.clone();
        cx.background_spawn(async move {
            let Ok(entries) = fs::read_dir(root) else {
                return;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if (name.starts_with("hush-page-") || name.starts_with("gpui-import-"))
                    && entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .is_ok_and(|time| time < start)
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        })
        .detach();
        cx.set_global(PageFiles { cache, open, save });
    }
}
