//! Local state under `~/.silicon-commit/`.
//!
//! The Rust package is stateless; the CLI is what remembers things. That means
//! exactly two files: the credentials of the profiles you have signed in to,
//! and the timestamp of the last update check.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

/// Everything the CLI remembers between runs.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct State {
    /// The profile used when `--profile` is not given.
    #[serde(default)]
    pub current: Option<String>,
    /// Signed-in profiles, keyed by name.
    #[serde(default)]
    pub profiles: std::collections::BTreeMap<String, Profile>,
    /// Unix seconds of the last crates.io update check.
    #[serde(default)]
    pub last_update_check: Option<i64>,
    /// Set once the user opts out of automatic updates.
    #[serde(default)]
    pub auto_update_disabled: bool,
    /// Testing environment keys the user has saved, keyed by environment UUID.
    #[serde(default)]
    pub testing_keys: std::collections::BTreeMap<String, String>,
}

/// One signed-in identity.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Profile {
    /// Commit deployment this profile talks to.
    pub base_url: String,
    /// Organization the session is bound to.
    pub org_id: String,
    /// Current access token.
    pub access_token: String,
    /// Current refresh token.
    pub refresh_token: String,
    /// Unix seconds at which the access token expires.
    pub expires_at: i64,
    /// The actor this profile signs in as.
    pub actor_id: String,
    /// `carbon` or `silicon`.
    pub actor_type: String,
}

impl State {
    /// Loads state, returning defaults when nothing has been saved yet.
    ///
    /// # Errors
    ///
    /// Returns an error when the file exists but cannot be read or parsed.
    pub fn load() -> Result<Self> {
        let path = state_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("parse {}; delete it to start fresh", path.display()))
    }

    /// Writes state back, creating the directory on first use.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub fn save(&self) -> Result<()> {
        let path = state_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
            restrict(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        fs::write(&path, body).with_context(|| format!("write {}", path.display()))?;
        // Tokens live here, so the file is never group- or world-readable.
        restrict(&path)?;
        Ok(())
    }

    /// Returns the named profile, or the current one.
    ///
    /// # Errors
    ///
    /// Returns an error naming the next command to run when no profile is
    /// signed in.
    pub fn profile(&self, name: Option<&str>) -> Result<(&str, &Profile)> {
        let name = name
            .map(str::to_owned)
            .or_else(|| self.current.clone())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no profile is signed in\n\nSign in first:\n  commit login --token-file -"
                )
            })?;
        self.profiles
            .get_key_value(&name)
            .map(|(key, value)| (key.as_str(), value))
            .ok_or_else(|| {
                let known = self
                    .profiles
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                if known.is_empty() {
                    anyhow::anyhow!(
                        "profile `{name}` is not signed in\n\nSign in first:\n  commit login --token-file -"
                    )
                } else {
                    anyhow::anyhow!(
                        "profile `{name}` is not signed in\n\nSigned-in profiles: {known}\n\nSwitch with:\n  commit profiles use <name>"
                    )
                }
            })
    }
}

/// Returns `~/.silicon-commit`.
///
/// # Errors
///
/// Returns an error when the home directory cannot be determined.
pub fn home() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| anyhow::anyhow!("cannot locate a home directory for CLI state"))?;
    if home.is_empty() {
        bail!("HOME is set but empty; cannot store CLI state");
    }
    Ok(PathBuf::from(home).join(".silicon-commit"))
}

fn state_path() -> Result<PathBuf> {
    Ok(home()?.join("state.json"))
}

#[cfg(unix)]
fn restrict(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let metadata = fs::metadata(path)?;
    let mode = if metadata.is_dir() { 0o700 } else { 0o600 };
    let mut permissions = metadata.permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
        .with_context(|| format!("restrict permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn restrict(_path: &Path) -> Result<()> {
    Ok(())
}
