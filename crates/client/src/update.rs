//! Keeping the client current.
//!
//! A compiled Rust library cannot replace code already loaded into a running
//! process. So the automatic updater advances the *consuming project's*
//! `Cargo.lock`, and the next build picks the new version up.
//!
//! Checks are driven by completed Commit requests, at most once an hour per
//! client and its clones. No background timer and no daemon runs, and a
//! registry outage never affects the request the caller actually made.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub use semver::Version;
use serde::Deserialize;

/// The crates.io package containing this client.
pub const CLIENT_CRATE: &str = "silicon-commit-client";

/// This compiled client's version.
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const CRATES_IO: &str = "https://crates.io/api/v1/crates";
const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// How long a check stays fresh.
pub(crate) const CHECK_INTERVAL: Duration = Duration::from_secs(3_600);

/// Whether the client maintains itself from crates.io.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UpdatePolicy {
    /// Check crates.io and advance the lockfile when a newer release exists.
    #[default]
    Automatic,
    /// Never contact crates.io and never invoke Cargo.
    Disabled,
}

impl UpdatePolicy {
    /// Resolves the policy from `SILICON_COMMIT_CLIENT_AUTO_UPDATE`.
    ///
    /// `0`, `false`, `no`, and `off` disable updates. Anything else, including
    /// an unset variable, leaves them on.
    #[must_use]
    pub fn from_environment() -> Self {
        match std::env::var("SILICON_COMMIT_CLIENT_AUTO_UPDATE") {
            Ok(value) if is_false(&value) => Self::Disabled,
            _ => Self::Automatic,
        }
    }
}

/// A comparison between the running version and crates.io.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    /// The version compiled into the caller.
    pub current: Version,
    /// The newest non-prerelease version on crates.io.
    pub latest: Version,
}

impl Release {
    /// Reports whether crates.io has something newer.
    #[must_use]
    pub fn update_available(&self) -> bool {
        self.latest > self.current
    }
}

/// What the automatic updater has done in this process.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum UpdateStatus {
    /// No request has completed a check yet.
    #[default]
    NotChecked,
    /// Updates are switched off.
    Disabled,
    /// No Cargo project was found from the working directory, so there is no
    /// lockfile to advance.
    NoCargoProject,
    /// The project already resolves the newest release.
    Current {
        /// The version in use.
        version: Version,
    },
    /// `Cargo.lock` was advanced; the next build loads this version.
    Updated {
        /// The version this process is running.
        from: Version,
        /// The version selected for the next build.
        to: Version,
    },
    /// The update is best-effort and did not complete. Requests continue.
    Failed {
        /// A human-readable reason.
        reason: String,
    },
}

/// An update check or Cargo invocation failed.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// The crates.io endpoint could not be built.
    #[error("invalid crates.io URL: {0}")]
    Url(#[from] url::ParseError),
    /// A version was not semantic versioning.
    #[error("invalid package version: {0}")]
    Version(#[from] semver::Error),
    /// crates.io could not be reached.
    #[error("cannot query crates.io: {0}")]
    Registry(#[from] reqwest::Error),
    /// crates.io returned no stable release.
    #[error("crates.io returned no stable version for {0}")]
    MissingStableVersion(String),
    /// The manifest path has no containing directory.
    #[error("Cargo manifest {0} has no parent directory")]
    InvalidManifest(PathBuf),
    /// Cargo could not be started.
    #[error("cannot run Cargo: {0}")]
    CargoIo(#[from] std::io::Error),
    /// Cargo ran and refused the update.
    #[error("Cargo failed while updating {package} to {version}")]
    CargoFailed {
        /// The package Cargo was asked to update.
        package: String,
        /// The exact release Cargo was asked to select.
        version: Version,
    },
}

/// Looks up the newest stable crates.io release for a package.
///
/// # Errors
///
/// Returns an error when the current version is invalid, crates.io is
/// unreachable or malformed, or the package has no stable release.
pub async fn check(package: &str, current: &str) -> Result<Release, UpdateError> {
    let current = Version::parse(current)?;
    let mut url = url::Url::parse(CRATES_IO)?;
    url.path_segments_mut()
        .map_err(|()| UpdateError::MissingStableVersion(package.to_owned()))?
        .push(package);
    let response = reqwest::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .user_agent(format!("{CLIENT_CRATE}/{CLIENT_VERSION} updater"))
        .build()?
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json::<CratesIoResponse>()
        .await?;
    let Some(latest) = response.package.max_stable_version else {
        return Err(UpdateError::MissingStableVersion(package.to_owned()));
    };
    Ok(Release {
        current,
        latest: Version::parse(&latest)?,
    })
}

/// Advances one dependency in a Cargo project's lockfile to an exact release.
///
/// The running process keeps its current code; the selected release is loaded
/// by the next build.
///
/// # Errors
///
/// Returns an error when Cargo cannot run or refuses the update, including
/// when the manifest pins an incompatible version.
pub fn update_dependency(
    manifest: &Path,
    package: &str,
    version: &Version,
) -> Result<(), UpdateError> {
    let Some(project) = manifest.parent() else {
        return Err(UpdateError::InvalidManifest(manifest.to_path_buf()));
    };
    let status = Command::new(cargo_program())
        .current_dir(project)
        // A library must not write Cargo's progress into its host's output,
        // and a registry outage must not keep retrying long after the
        // caller's actual request finished.
        .env("CARGO_HTTP_TIMEOUT", "10")
        .env("CARGO_NET_RETRY", "0")
        .arg("update")
        .arg("--manifest-path")
        .arg(manifest)
        .arg("-p")
        .arg(package)
        .arg("--precise")
        .arg(version.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(UpdateError::CargoFailed {
            package: package.to_owned(),
            version: version.clone(),
        })
    }
}

/// Finds the nearest `Cargo.toml` at or above the working directory.
#[must_use]
pub fn locate_manifest() -> Option<PathBuf> {
    let mut directory = std::env::current_dir().ok()?;
    loop {
        let candidate = directory.join("Cargo.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !directory.pop() {
            return None;
        }
    }
}

/// Runs one best-effort maintenance pass and reports what happened.
pub(crate) async fn maintain(manifest: Option<PathBuf>) -> UpdateStatus {
    let release = match check(CLIENT_CRATE, CLIENT_VERSION).await {
        Ok(release) => release,
        Err(error) => {
            return UpdateStatus::Failed {
                reason: error.to_string(),
            };
        }
    };
    if !release.update_available() {
        return UpdateStatus::Current {
            version: release.current,
        };
    }
    let Some(manifest) = manifest.or_else(locate_manifest) else {
        return UpdateStatus::NoCargoProject;
    };
    match update_dependency(&manifest, CLIENT_CRATE, &release.latest) {
        Ok(()) => UpdateStatus::Updated {
            from: release.current,
            to: release.latest,
        },
        Err(error) => UpdateStatus::Failed {
            reason: error.to_string(),
        },
    }
}

fn cargo_program() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo"))
}

fn is_false(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

#[derive(Deserialize)]
struct CratesIoResponse {
    #[serde(rename = "crate")]
    package: CratesIoPackage,
}

#[derive(Deserialize)]
struct CratesIoPackage {
    max_stable_version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{Release, UpdatePolicy, Version, is_false, locate_manifest};

    #[test]
    fn falsey_values_disable_updates() {
        for value in ["0", "false", "FALSE", " no ", "off"] {
            assert!(is_false(value), "{value} should disable updates");
        }
        for value in ["1", "true", "yes", "", "maybe"] {
            assert!(!is_false(value), "{value} should not disable updates");
        }
    }

    #[test]
    fn the_default_policy_is_automatic() {
        assert_eq!(UpdatePolicy::default(), UpdatePolicy::Automatic);
    }

    #[test]
    fn an_update_is_available_only_when_crates_io_is_ahead() -> Result<(), semver::Error> {
        let release = Release {
            current: Version::parse("0.1.0")?,
            latest: Version::parse("0.2.0")?,
        };
        assert!(release.update_available());

        let release = Release {
            current: Version::parse("0.2.0")?,
            latest: Version::parse("0.2.0")?,
        };
        assert!(!release.update_available());
        Ok(())
    }

    #[test]
    fn the_manifest_is_found_from_within_the_project() {
        // This test itself runs inside a Cargo project.
        assert!(locate_manifest().is_some());
    }
}
