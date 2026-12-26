//! Tokens of paired daemons. Reading the keychain may ask the user and so may take
//! any amount of time: never call this on the UI thread.

use hush_core::ids::MachineId;
use hush_net::client::{Connection, Options};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone)]
pub enum Secrets {
    #[cfg(target_os = "macos")]
    Keychain,
    /// One file only its owner can read.
    File(PathBuf),
    /// The program around these views keeps them, and the connections too.
    Kept(Arc<dyn Keeper>),
}

/// A program whose connections outlive its window, such as the phone's: a service goes
/// on listening there. It may open its connections before the app asks for them.
pub trait Keeper: std::fmt::Debug + Send + Sync {
    /// How daemons list this device.
    fn device(&self) -> String;
    fn token(&self, machine: MachineId) -> Result<String, String>;
    fn keep(&self, machine: MachineId, token: &str) -> Result<(), String>;
    /// Delete the token and close the connection.
    fn forget(&self, machine: MachineId) -> Result<(), String>;
    /// Called inside a Tokio runtime.
    fn open(&self, machine: MachineId, options: Options) -> Connection;
}

#[cfg(target_os = "macos")]
const SERVICE: &str = "hush device token";

impl Secrets {
    /// Where this system keeps secrets.
    pub fn system() -> Self {
        #[cfg(target_os = "macos")]
        return Self::Keychain;
        #[cfg(not(target_os = "macos"))]
        Self::File(hush_net::local::data_dir().join("app-tokens.json"))
    }

    pub fn get(&self, machine: MachineId) -> Result<String, String> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Keychain => {
                let found =
                    security_framework::passwords::get_generic_password(SERVICE, &account(machine));
                let bytes = found.map_err(|e| format!("the keychain says \"{e}\"."))?;
                String::from_utf8(bytes).map_err(|_| "its token is damaged.".into())
            }
            Self::File(file) => read(file)
                .map_err(|e| format!("{}: {e}.", file.display()))?
                .remove(&account(machine))
                .ok_or_else(|| "its token is missing.".into()),
            Self::Kept(keeper) => keeper.token(machine),
        }
    }

    pub fn set(&self, machine: MachineId, token: &str) -> Result<(), String> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Keychain => security_framework::passwords::set_generic_password(
                SERVICE,
                &account(machine),
                token.as_bytes(),
            )
            .map_err(|e| e.to_string()),
            Self::File(file) => edit(file, |tokens| {
                tokens.insert(account(machine), token.into());
            }),
            Self::Kept(keeper) => keeper.keep(machine, token),
        }
    }

    pub fn delete(&self, machine: MachineId) {
        let deleted = match self {
            #[cfg(target_os = "macos")]
            Self::Keychain => {
                security_framework::passwords::delete_generic_password(SERVICE, &account(machine))
                    .map_err(|e| e.to_string())
            }
            Self::File(file) => edit(file, |tokens| {
                tokens.remove(&account(machine));
            }),
            Self::Kept(keeper) => keeper.forget(machine),
        };
        if let Err(error) = deleted {
            tracing::warn!("cannot delete the token of {machine}: {error}");
        }
    }
}

fn account(machine: MachineId) -> String {
    machine.to_string()
}

fn read(file: &Path) -> io::Result<BTreeMap<String, String>> {
    match fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

fn edit(file: &Path, change: impl FnOnce(&mut BTreeMap<String, String>)) -> Result<(), String> {
    let save = || -> io::Result<()> {
        let mut tokens = read(file)?;
        change(&mut tokens);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let temporary = file.with_extension("new");
        let _ = fs::remove_file(&temporary); // its mode would survive
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(&serde_json::to_vec(&tokens)?)?;
        out.sync_all()?;
        fs::rename(temporary, file)
    };
    save().map_err(|e| format!("{}: {e}", file.display()))
}
