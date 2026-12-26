use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("HUSH_DATA_DIR") {
        return dir.into();
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support/hush");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map_or_else(|| home.join(".local/share"), PathBuf::from)
        .join("hush")
}

pub fn socket() -> PathBuf {
    std::env::var_os("HUSH_SOCKET").map_or_else(|| data_dir().join("run/daemon.sock"), Into::into)
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("HUSH_CONFIG_DIR") {
        return dir.into();
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    std::env::var_os("XDG_CONFIG_HOME")
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("hush")
}
