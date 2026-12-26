//! Addresses saved with `commit config backend-url` and `commit config accounts-backend-url`,
//! kept in `<home>/.commit/settings.json` for every profile. They hold no secrets.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{CliError, state};

/// The saved addresses; one that was never saved is left out of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Commit's backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_url: Option<String>,
    /// The Silicon Accounts backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts_backend_url: Option<String>,
}

/// `<home>/.commit/settings.json`.
pub fn path() -> PathBuf {
    state::directory().join("settings.json")
}

/// Reads the saved addresses. A damaged file is an error: guessing could sign someone in at
/// a Silicon Accounts they did not choose.
pub fn load() -> Result<Settings, CliError> {
    let path = path();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => {
            return Err(CliError::io(
                format!("could not read {}", path.display()),
                &e,
            ));
        }
    };
    serde_json::from_slice(&bytes).map_err(|_| {
        CliError::new(
            "unreadable_settings",
            format!("The saved settings file {} is damaged.", path.display()),
        )
        .hint("Delete that file, then save the addresses again with `commit config`.")
    })
}

/// Saves the addresses (atomically, mode 0600).
pub fn save(settings: &Settings) -> Result<(), CliError> {
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|e| CliError::new("io_error", format!("could not encode the settings: {e}")))?;
    state::private_write(&path(), &bytes)
}
