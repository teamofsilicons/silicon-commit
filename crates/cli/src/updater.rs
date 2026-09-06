//! Keeping the CLI current.
//!
//! Automatic updates are on by default and check crates.io at most once an
//! hour. The check runs *after* a command finishes, so it never delays the
//! work you asked for, and a failure to reach crates.io is never fatal: an
//! offline machine still runs every command.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;

use crate::store::State;

/// How long a check stays fresh.
const CHECK_INTERVAL: Duration = Duration::from_secs(3_600);

const CRATE_NAME: &str = "silicon-commit-cli";

/// Runs an update check when the last one is older than an hour.
///
/// Returns the version installed, when one was.
pub async fn maybe_update(state: &mut State) -> Option<String> {
    if state.auto_update_disabled || !due(state) {
        return None;
    }
    state.last_update_check = Some(now());
    // Recording the attempt matters more than recording the outcome: a
    // crates.io outage must not turn into a check on every single command.
    let _ = state.save();

    let latest = latest_version().await.ok()??;
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
    if latest <= current {
        return None;
    }
    install(&latest).await.ok()?;
    Some(latest.to_string())
}

/// Reports whether an update check is due.
pub fn due(state: &State) -> bool {
    state.last_update_check.is_none_or(|last| {
        now().saturating_sub(last) >= i64::try_from(CHECK_INTERVAL.as_secs()).unwrap_or(3_600)
    })
}

/// Asks crates.io for the newest stable release.
///
/// # Errors
///
/// Returns an error when crates.io cannot be reached or its answer is
/// unreadable.
pub async fn latest_version() -> Result<Option<semver::Version>> {
    let output = tokio::process::Command::new("cargo")
        .args(["search", CRATE_NAME, "--limit", "1"])
        .output()
        .await?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // `cargo search` prints: name = "x.y.z"    # description
    let version = text
        .lines()
        .find(|line| line.starts_with(CRATE_NAME))
        .and_then(|line| line.split('"').nth(1))
        .and_then(|version| semver::Version::parse(version).ok());
    Ok(version)
}

/// Installs one published version over the running one.
///
/// # Errors
///
/// Returns an error when `cargo install` fails.
pub async fn install(version: &semver::Version) -> Result<()> {
    let status = tokio::process::Command::new("cargo")
        .args([
            "install",
            CRATE_NAME,
            "--version",
            &version.to_string(),
            "--locked",
        ])
        .status()
        .await?;
    if status.success() {
        Ok(())
    } else {
        anyhow::bail!("cargo install {CRATE_NAME} {version} failed")
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0))
}
