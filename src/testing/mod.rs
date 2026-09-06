//! Testing environments: a complete, sandboxed replica of Commit.
//!
//! A testing environment is not a mock. It is the same code, the same schema,
//! and the same authorization rules, pointed at a separate database and at an
//! IAM *testing* environment. Anything callable in production is callable here.
//!
//! # Where the data lives
//!
//! Control records — the link between a Commit environment, its IAM testing
//! environment, and its keys — live in the production database in
//! `commit.testing_environments`. No test data is ever written there.
//!
//! Test data lives in a separate testing database, where each environment owns
//! a private schema built by replaying Commit's own migrations. Every table in
//! that schema additionally carries a `testing_environment_id` column pinned by
//! a `CHECK` constraint, so even a defective query cannot write a row that
//! belongs to another environment.
//!
//! # Keys
//!
//! Creating an environment returns a 32-character alphanumeric root key. Anyone
//! holding it acts as the environment's god: they may clean it, and they may
//! use it to reach the environment as any IAM-authenticated test identity. The
//! key is stored encrypted, alongside a digest that makes a presented key
//! resolvable without decrypting every row.

mod handlers;
pub mod storage;

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime},
};

use subtle::ConstantTimeEq as _;

use aes_gcm::{
    Aes256Gcm, KeyInit as _, Nonce,
    aead::{Aead as _, OsRng, Payload, rand_core::RngCore as _},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use uuid::Uuid;

pub(crate) use handlers::{clean, create, delete, get, key as read_key, list, restore, rotate_key};

use crate::{
    api::AppState,
    config::{Settings, TestingSettings},
    domain::ActorType,
    error::AppError,
};

/// Public metadata for one testing environment.
///
/// The root key is never part of this projection: it is returned only by the
/// operations that explicitly mint or disclose it.
#[derive(Clone, Debug, FromRow, Serialize)]
pub struct TestingEnvironment {
    /// Commit environment UUID, which the CLI accepts as `--test`.
    pub environment_id: Uuid,
    /// IAM's internal organization UUID.
    #[serde(skip_serializing)]
    pub organization_id: Uuid,
    /// Owning public organization handle.
    pub org_id: String,
    /// Membership that created the environment.
    pub creator_membership_id: Uuid,
    /// Creator's actor kind.
    pub creator_actor_type: ActorType,
    /// Creator's public actor handle.
    pub creator_actor_id: String,
    /// Human-readable environment name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Paired IAM testing environment.
    pub iam_environment_id: Uuid,
    /// Application ID used inside the paired IAM environment.
    pub iam_app_id: String,
    /// `active` or `deleted`.
    pub status: String,
    /// Increments on every lifecycle change, including key rotation.
    pub version: i64,
    /// When the environment was created.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last accepted request inside the environment.
    #[serde(with = "time::serde::rfc3339")]
    pub last_activity_at: OffsetDateTime,
    /// When the environment was deleted, if it was.
    #[serde(with = "time::serde::rfc3339::option")]
    pub deleted_at: Option<OffsetDateTime>,
    /// Deadline after which a deleted environment is destroyed permanently.
    #[serde(with = "time::serde::rfc3339::option")]
    pub purge_after: Option<OffsetDateTime>,
}

/// A live, cached runtime for one testing environment.
struct TestingRuntime {
    version: i64,
    state: AppState,
    pool: PgPool,
}

/// Owns every testing environment's control record and live runtime.
pub struct TestingRegistry {
    production: PgPool,
    settings: Arc<Settings>,
    testing: TestingSettings,
    cipher: Aes256Gcm,
    runtimes: Mutex<HashMap<Uuid, TestingRuntime>>,
    /// Serializes runtime construction so a lifecycle change and a first use
    /// cannot provision the same schema concurrently.
    initialization: Mutex<()>,
}

impl TestingRegistry {
    /// Builds the registry from validated settings.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured encryption key is not exactly 32
    /// bytes of base64.
    pub fn new(
        production: PgPool,
        settings: Arc<Settings>,
        testing: TestingSettings,
    ) -> Result<Self, AppError> {
        let key = STANDARD
            .decode(testing.encryption_key.expose_secret())
            .map_err(|_| AppError::BadGateway)?;
        let key: [u8; 32] = key.try_into().map_err(|_| AppError::BadGateway)?;
        Ok(Self {
            production,
            settings,
            testing,
            cipher: Aes256Gcm::new(&key.into()),
            runtimes: Mutex::new(HashMap::new()),
            initialization: Mutex::new(()),
        })
    }

    /// Borrows the production pool holding the control records.
    pub(crate) const fn production(&self) -> &PgPool {
        &self.production
    }

    /// Borrows the testing policy.
    pub(crate) const fn settings(&self) -> &TestingSettings {
        &self.testing
    }

    /// Resolves a presented root key to its environment's live runtime.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::Unauthenticated`] for a malformed or unknown key and
    /// for any environment that is not active.
    pub async fn runtime_for_key(
        &self,
        parent: &AppState,
        key: &SecretString,
    ) -> Result<AppState, AppError> {
        validate_root_key(key.expose_secret())?;
        let digest = key_digest(key.expose_secret());
        let environment: TestingEnvironment = sqlx::query_as(
            r#"
            SELECT *
            FROM commit.testing_environments
            WHERE root_key_digest = $1
              AND status = 'active'
            "#,
        )
        .bind(digest.as_slice())
        .fetch_optional(&self.production)
        .await?
        .ok_or(AppError::Unauthenticated)?;

        // The digest lookup already proved possession; the constant-time
        // comparison against the decrypted key closes the door on a digest
        // collision being treated as authentication.
        let stored = self.stored_root_key(environment.environment_id).await?;
        if !bool::from(
            stored
                .expose_secret()
                .as_bytes()
                .ct_eq(key.expose_secret().as_bytes()),
        ) {
            return Err(AppError::Unauthenticated);
        }

        let state = self.state_for(parent, &environment).await?;
        self.touch(environment.environment_id).await?;
        Ok(state)
    }

    /// Records activity, which is what keeps an environment from being
    /// auto-deleted for idleness.
    async fn touch(&self, environment_id: Uuid) -> Result<(), AppError> {
        sqlx::query(
            r#"
            UPDATE commit.testing_environments
            SET last_activity_at = transaction_timestamp()
            WHERE environment_id = $1
              AND status = 'active'
            "#,
        )
        .bind(environment_id)
        .execute(&self.production)
        .await?;
        Ok(())
    }

    async fn stored_root_key(&self, environment_id: Uuid) -> Result<SecretString, AppError> {
        let ciphertext: String = sqlx::query_scalar(
            r#"
            SELECT root_key_ciphertext
            FROM commit.testing_environments
            WHERE environment_id = $1
              AND status = 'active'
              AND root_key_ciphertext IS NOT NULL
            "#,
        )
        .bind(environment_id)
        .fetch_optional(&self.production)
        .await?
        .ok_or(AppError::Unauthenticated)?;
        self.decrypt(environment_id, "root-key", &ciphertext)
    }

    /// Authenticated encryption bound to the environment and the secret's role,
    /// so a ciphertext cannot be moved between environments or between fields.
    fn encrypt(
        &self,
        environment_id: Uuid,
        purpose: &str,
        secret: &SecretString,
    ) -> Result<String, AppError> {
        let mut nonce = [0_u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let associated = associated_data(environment_id, purpose);
        let ciphertext = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.expose_secret().as_bytes(),
                    aad: associated.as_bytes(),
                },
            )
            .map_err(|_| AppError::BadGateway)?;
        Ok(format!(
            "{}.{}",
            STANDARD.encode(nonce),
            STANDARD.encode(ciphertext)
        ))
    }

    fn decrypt(
        &self,
        environment_id: Uuid,
        purpose: &str,
        stored: &str,
    ) -> Result<SecretString, AppError> {
        let (nonce, ciphertext) = stored.split_once('.').ok_or(AppError::BadGateway)?;
        let nonce = STANDARD.decode(nonce).map_err(|_| AppError::BadGateway)?;
        let ciphertext = STANDARD
            .decode(ciphertext)
            .map_err(|_| AppError::BadGateway)?;
        let associated = associated_data(environment_id, purpose);
        let plaintext = self
            .cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: associated.as_bytes(),
                },
            )
            .map_err(|_| AppError::BadGateway)?;
        String::from_utf8(plaintext)
            .map(SecretString::from)
            .map_err(|_| AppError::BadGateway)
    }
}

fn associated_data(environment_id: Uuid, purpose: &str) -> String {
    format!("silicon-commit:testing:{environment_id}:{purpose}")
}

/// The schema one environment owns inside the testing database.
fn schema_name(environment_id: Uuid) -> String {
    format!("commit_test_{}", environment_id.simple())
}

/// Generates a fresh 32-character alphanumeric root key.
fn new_root_key() -> SecretString {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

    let mut key = String::with_capacity(32);
    let mut buffer = [0_u8; 64];
    while key.len() < 32 {
        OsRng.fill_bytes(&mut buffer);
        for byte in buffer {
            // Rejection sampling keeps every character equally likely.
            if usize::from(byte) < 256 - (256 % ALPHABET.len()) {
                key.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
                if key.len() == 32 {
                    break;
                }
            }
        }
    }
    SecretString::from(key)
}

fn key_digest(key: &str) -> Vec<u8> {
    Sha256::digest(key.as_bytes()).to_vec()
}

fn validate_root_key(key: &str) -> Result<(), AppError> {
    if key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(AppError::Unauthenticated)
    }
}

/// Converts a policy duration into the offset arithmetic Postgres accepts.
fn as_interval(duration: Duration) -> Result<time::Duration, AppError> {
    time::Duration::try_from(duration).map_err(|_| AppError::BadGateway)
}

/// Current wall clock, used only for deadline arithmetic in tests.
#[allow(dead_code)]
fn now() -> SystemTime {
    SystemTime::now()
}

#[cfg(test)]
mod tests {
    use super::{new_root_key, validate_root_key};
    use secrecy::ExposeSecret as _;

    #[test]
    fn generated_root_keys_match_the_published_shape() {
        for _ in 0..64 {
            let key = new_root_key();
            assert_eq!(key.expose_secret().len(), 32);
            assert!(validate_root_key(key.expose_secret()).is_ok());
        }
    }

    #[test]
    fn malformed_root_keys_are_refused() {
        assert!(validate_root_key("").is_err());
        assert!(validate_root_key("short").is_err());
        assert!(validate_root_key(&"a".repeat(33)).is_err());
        assert!(validate_root_key(&format!("{}-", "a".repeat(31))).is_err());
    }
}
