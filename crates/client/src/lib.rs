//! Stateless client for Silicon Commit.
//!
//! This crate is the primary interface to Commit: everything a caller can do
//! over HTTP has a method here. It holds no files, no session store, and no
//! background tasks — the caller owns its credentials and decides what to do
//! when one expires. The `commit` CLI is one such caller, and has no
//! capability this crate does not.
//!
//! Only client-side operations are exposed. Commit's internal machinery — the
//! outbox worker, the IAM event receiver, schema provisioning — is not
//! reachable from here.
//!
//! # Getting started
//!
//! ```no_run
//! use silicon_commit_client::{Client, models};
//!
//! # async fn run() -> silicon_commit_client::Result<()> {
//! let client = Client::new("https://backend.commit.teamofsilicons.com")?;
//!
//! // IAM issues the short-lived token; Commit exchanges it. Neither this
//! // crate nor the CLI ever sees the caller's IAM credentials.
//! let session = client.login("slt_from_the_iam_callback", "login-1").await?;
//!
//! let client = client.with_auth(session.access_token, session.org_id);
//! let todos = client.todos(&models::TodoQuery::default()).await?;
//! println!("{} todos", todos.items.len());
//! # Ok(())
//! # }
//! ```
//!
//! # Idempotency
//!
//! Every mutating call takes an idempotency key. Commit binds the key to the
//! caller, route, and request body, and replays the original response for a
//! repeat of the same request — so a retry must present the *same* key, and a
//! genuinely new operation must present a new one.
//!
//! # Dependency maintenance
//!
//! On a completed request, at most once an hour, the client checks crates.io
//! for a newer stable release. Compiled code cannot be hot-swapped, so an
//! update advances the consuming project's `Cargo.lock` and the next build
//! loads it. Opt out with [`Client::auto_update`] or
//! `SILICON_COMMIT_CLIENT_AUTO_UPDATE=false`, and inspect
//! [`Client::update_status`] to see what happened. A missing manifest, an
//! offline registry, or a failed Cargo command never affects the request.
//!
//! # Testing environments
//!
//! [`Client::with_test_key`] points the same client at a testing environment.
//! Every method then runs against that sandbox: the routes, request bodies,
//! and responses are identical, which is what makes a testing environment
//! worth testing against.

pub mod models;
pub mod update;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use reqwest::{Client as HttpClient, Method, RequestBuilder, StatusCode};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

pub use models::*;
pub use update::{UpdatePolicy, UpdateStatus};

/// A result from a Commit call.
pub type Result<T> = std::result::Result<T, Error>;

/// Header carrying a testing environment's root key.
const TEST_KEY_HEADER: &str = "x-commit-test-key";

/// Why a call did not succeed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The client was configured with something unusable.
    #[error("invalid client configuration: {0}")]
    Configuration(String),
    /// The request never produced a response.
    #[error("Commit transport failed: {0}")]
    Transport(#[from] reqwest::Error),
    /// Commit answered with an error status.
    #[error("Commit returned HTTP {status}: {code}")]
    Api {
        /// HTTP status.
        status: u16,
        /// Stable machine-readable error code.
        code: String,
        /// The full response body, which carries per-field validation detail.
        body: Box<Value>,
        /// Correlation ID for the failed request, when Commit sent one.
        request_id: Option<String>,
        /// Seconds to wait before retrying, when Commit asked for a delay.
        retry_after: Option<String>,
    },
    /// A successful response did not match the contract.
    #[error("invalid Commit response: {0}")]
    Decode(#[from] serde_json::Error),
}

impl Error {
    /// Reports whether retrying the identical request could succeed.
    ///
    /// A retried mutation must reuse its original idempotency key.
    #[must_use]
    pub const fn retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Api { status, .. } => matches!(status, 408 | 429 | 500..=599),
            _ => false,
        }
    }

    /// Reports whether the credential was rejected.
    #[must_use]
    pub const fn unauthorized(&self) -> bool {
        matches!(self, Self::Api { status: 401, .. })
    }

    /// Reports whether the resource does not exist or is not visible.
    #[must_use]
    pub const fn not_found(&self) -> bool {
        matches!(self, Self::Api { status: 404, .. })
    }

    /// Returns the stable error code, when Commit sent one.
    #[must_use]
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Api { code, .. } => Some(code),
            _ => None,
        }
    }

    /// Returns a human-readable message from the error body, when present.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Api { body, .. } => body.get("message").and_then(Value::as_str),
            _ => None,
        }
    }
}

/// An immutable Commit connection.
///
/// `Debug` deliberately omits the bearer token and the testing key.
#[derive(Clone)]
pub struct Client {
    http: HttpClient,
    base: Url,
    token: Option<String>,
    org_id: Option<String>,
    test_key: Option<String>,
    update: UpdatePolicy,
    manifest: Option<std::path::PathBuf>,
    maintenance: Arc<Mutex<Maintenance>>,
}

/// Shared update state. Clones of a client share one check schedule, so a
/// program holding several clients still checks at most once an hour.
#[derive(Debug, Default)]
struct Maintenance {
    last_check: Option<Instant>,
    status: UpdateStatus,
}

// The token and testing key are omitted on purpose: `Debug` output ends up in
// logs and bug reports, and a credential must never travel that way.
#[allow(clippy::missing_fields_in_debug)]
impl std::fmt::Debug for Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Client")
            .field("base", &self.base.as_str())
            .field("org_id", &self.org_id)
            .field("authenticated", &self.token.is_some())
            .field("testing", &self.test_key.is_some())
            .finish()
    }
}

impl Client {
    /// Creates a client for a Commit deployment.
    ///
    /// Accepts either an origin or a full `/api/v1` base. Plain HTTP is
    /// allowed only for loopback hosts, so a misconfigured production URL
    /// cannot silently send tokens in the clear.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Configuration`] for a malformed or unsafe URL.
    pub fn new(base: impl AsRef<str>) -> Result<Self> {
        let mut base =
            Url::parse(base.as_ref()).map_err(|error| Error::Configuration(error.to_string()))?;
        if base.query().is_some() || base.fragment().is_some() {
            return Err(Error::Configuration(
                "base URL must not carry a query or fragment".into(),
            ));
        }
        let loopback = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
        match base.scheme() {
            "https" => {}
            "http" if loopback => {}
            "http" => {
                return Err(Error::Configuration(
                    "refusing plain HTTP for a non-loopback host".into(),
                ));
            }
            other => {
                return Err(Error::Configuration(format!(
                    "unsupported scheme `{other}`"
                )));
            }
        }

        let path = base.path().trim_end_matches('/');
        let path = if path.is_empty() {
            "/api/v1/".to_owned()
        } else {
            format!("{path}/")
        };
        base.set_path(&path);

        Ok(Self {
            http: HttpClient::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(45))
                .user_agent(concat!("silicon-commit-client/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base,
            token: None,
            org_id: None,
            test_key: None,
            update: UpdatePolicy::from_environment(),
            manifest: None,
            maintenance: Arc::new(Mutex::new(Maintenance::default())),
        })
    }

    /// Sets whether the client maintains itself from crates.io.
    ///
    /// A compiled library cannot replace running code, so an update advances
    /// the consuming project's `Cargo.lock`; the next build loads it. Checks
    /// are driven by completed requests, at most once an hour, and a failure
    /// never affects the request that triggered them.
    #[must_use]
    pub const fn auto_update(mut self, policy: UpdatePolicy) -> Self {
        self.update = policy;
        self
    }

    /// Points self-maintenance at a specific `Cargo.toml`.
    ///
    /// By default the nearest manifest at or above the working directory is
    /// used, which is right for a binary run from its own project and wrong
    /// for one run from somewhere else.
    #[must_use]
    pub fn update_manifest(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.manifest = Some(path.into());
        self
    }

    /// Reports what automatic maintenance has done in this process.
    #[must_use]
    pub fn update_status(&self) -> UpdateStatus {
        self.maintenance
            .lock()
            .map_or(UpdateStatus::NotChecked, |state| state.status.clone())
    }

    /// Returns a client that authenticates as one actor in one organization.
    #[must_use]
    pub fn with_auth(mut self, token: impl Into<String>, org_id: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self.org_id = Some(org_id.into());
        self
    }

    /// Returns a client whose every call runs inside a testing environment.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Configuration`] unless the key is exactly 32
    /// alphanumeric characters.
    pub fn with_test_key(mut self, key: impl Into<String>) -> Result<Self> {
        let key = key.into();
        if key.len() != 32 || !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(Error::Configuration(
                "a testing environment key is exactly 32 alphanumeric characters".into(),
            ));
        }
        self.test_key = Some(key);
        Ok(self)
    }

    /// Returns a client that runs against production again.
    #[must_use]
    pub fn without_test_key(mut self) -> Self {
        self.test_key = None;
        self
    }

    /// Reports whether this client is pointed at a testing environment.
    #[must_use]
    pub const fn is_testing(&self) -> bool {
        self.test_key.is_some()
    }

    /// Returns the configured base URL.
    #[must_use]
    pub const fn base_url(&self) -> &Url {
        &self.base
    }

    // ---- sessions ----------------------------------------------------

    /// Exchanges an IAM short-lived token for a Commit session.
    ///
    /// # Errors
    ///
    /// Returns an error when IAM or Commit rejects the token.
    pub async fn login(&self, short_lived_token: &str, key: &str) -> Result<Session> {
        self.send(
            Method::POST,
            "auth/login",
            Some(key),
            Some(&json!({ "short_lived_token": short_lived_token })),
        )
        .await
    }

    /// Exchanges a refresh token for a new session.
    ///
    /// # Errors
    ///
    /// Returns an error when the refresh token is rejected.
    pub async fn refresh(&self, refresh_token: &str, key: &str) -> Result<Session> {
        self.send(
            Method::POST,
            "auth/refresh",
            Some(key),
            Some(&json!({ "refresh_token": refresh_token })),
        )
        .await
    }

    /// Revokes a token. A refresh token ends the whole session family.
    ///
    /// # Errors
    ///
    /// Returns an error when the revocation is rejected.
    pub async fn logout(&self, token: &str, key: &str) -> Result<()> {
        self.send_empty(
            Method::POST,
            "auth/logout",
            Some(key),
            Some(&json!({ "token": token })),
        )
        .await
    }

    /// Reports the caller's own identity and authority.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential is rejected.
    pub async fn me(&self) -> Result<Identity> {
        self.send(Method::GET, "auth/me", None, None::<&()>).await
    }

    // ---- todos -------------------------------------------------------

    /// Lists todos.
    ///
    /// # Errors
    ///
    /// Returns an error when the filters are invalid or the call is refused.
    pub async fn todos(&self, query: &TodoQuery) -> Result<Page<Todo>> {
        let request = self.request(Method::GET, "todos")?.query(&query.to_pairs());
        self.execute(request).await
    }

    /// Creates a todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the todo is invalid or the assignee cannot be
    /// resolved.
    pub async fn create_todo(&self, todo: &TodoCreate, key: &str) -> Result<Created> {
        self.send(Method::POST, "todos", Some(key), Some(todo))
            .await
    }

    /// Reads one todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the todo does not exist or is not visible.
    pub async fn todo(&self, id: Uuid) -> Result<Todo> {
        self.send(Method::GET, &format!("todos/{id}"), None, None::<&()>)
            .await
    }

    /// Updates one todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the patch is invalid or the call is refused.
    pub async fn update_todo(&self, id: Uuid, patch: &TodoPatch, key: &str) -> Result<Todo> {
        self.send(
            Method::PATCH,
            &format!("todos/{id}"),
            Some(key),
            Some(patch),
        )
        .await
    }

    /// Deletes one todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the todo does not exist or the call is refused.
    pub async fn delete_todo(&self, id: Uuid, key: &str) -> Result<()> {
        self.send_empty(
            Method::DELETE,
            &format!("todos/{id}"),
            Some(key),
            None::<&()>,
        )
        .await
    }

    /// Lists a todo's notes.
    ///
    /// # Errors
    ///
    /// Returns an error when the todo is not visible.
    pub async fn todo_notes(&self, id: Uuid) -> Result<Page<TodoNote>> {
        self.send(Method::GET, &format!("todos/{id}/notes"), None, None::<&()>)
            .await
    }

    /// Adds a note to a todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the note is invalid or the call is refused.
    pub async fn add_todo_note(&self, id: Uuid, body: &str, key: &str) -> Result<Created> {
        self.send(
            Method::POST,
            &format!("todos/{id}/notes"),
            Some(key),
            Some(&json!({ "body": body })),
        )
        .await
    }

    /// Reads the caller's subscription to one todo.
    ///
    /// # Errors
    ///
    /// Returns an error when the todo is not visible.
    pub async fn todo_subscription(&self, id: Uuid) -> Result<TodoSubscription> {
        self.send(
            Method::GET,
            &format!("todos/{id}/notification-subscription"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Replaces the caller's subscription to one todo.
    ///
    /// `expected_version` is the version last read; Commit refuses the write
    /// if somebody else changed it meanwhile.
    ///
    /// # Errors
    ///
    /// Returns an error when the version does not match or the rule is
    /// invalid.
    pub async fn set_todo_subscription(
        &self,
        id: Uuid,
        rule: Option<&NotificationRule>,
        expected_version: i64,
        key: &str,
    ) -> Result<TodoSubscription> {
        let request = self
            .request(
                Method::PUT,
                &format!("todos/{id}/notification-subscription"),
            )?
            .header("idempotency-key", key)
            .header(reqwest::header::IF_MATCH, format!("\"{expected_version}\""))
            .json(&json!({ "subscription": rule }));
        self.execute(request).await
    }

    // ---- projects ----------------------------------------------------

    /// Lists projects.
    ///
    /// # Errors
    ///
    /// Returns an error when the call is refused.
    pub async fn projects(
        &self,
        status: Option<ProjectStatus>,
        cursor: Option<&str>,
        limit: Option<u16>,
    ) -> Result<Page<Project>> {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(status) = status {
            pairs.push(("status", status.as_str().to_owned()));
        }
        if let Some(cursor) = cursor {
            pairs.push(("cursor", cursor.to_owned()));
        }
        if let Some(limit) = limit {
            pairs.push(("limit", limit.to_string()));
        }
        let request = self.request(Method::GET, "projects")?.query(&pairs);
        self.execute(request).await
    }

    /// Creates a project.
    ///
    /// # Errors
    ///
    /// Returns an error when the project is invalid or the call is refused.
    pub async fn create_project(&self, project: &ProjectCreate, key: &str) -> Result<Created> {
        self.send(Method::POST, "projects", Some(key), Some(project))
            .await
    }

    /// Reads one project.
    ///
    /// # Errors
    ///
    /// Returns an error when the project does not exist.
    pub async fn project(&self, id: Uuid) -> Result<Project> {
        self.send(Method::GET, &format!("projects/{id}"), None, None::<&()>)
            .await
    }

    /// Updates one project.
    ///
    /// # Errors
    ///
    /// Returns an error when the patch is invalid or the call is refused.
    pub async fn update_project(
        &self,
        id: Uuid,
        patch: &ProjectPatch,
        key: &str,
    ) -> Result<Project> {
        self.send(
            Method::PATCH,
            &format!("projects/{id}"),
            Some(key),
            Some(patch),
        )
        .await
    }

    /// Reads a project's diary.
    ///
    /// # Errors
    ///
    /// Returns an error when the project is not visible.
    pub async fn diary(&self, id: Uuid) -> Result<Diary> {
        self.send(
            Method::GET,
            &format!("projects/{id}/diary"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Replaces a project's diary.
    ///
    /// # Errors
    ///
    /// Returns an error when the version does not match or the body exceeds
    /// the published word limit.
    pub async fn set_diary(
        &self,
        id: Uuid,
        body: &str,
        expected_version: i64,
        key: &str,
    ) -> Result<Diary> {
        let request = self
            .request(Method::PUT, &format!("projects/{id}/diary"))?
            .header("idempotency-key", key)
            .header(reqwest::header::IF_MATCH, format!("\"{expected_version}\""))
            .json(&json!({ "body": body }));
        self.execute(request).await
    }

    /// Lists a project's tasks.
    ///
    /// # Errors
    ///
    /// Returns an error when the project is not visible.
    pub async fn project_tasks(&self, id: Uuid) -> Result<Page<ProjectTask>> {
        self.send(
            Method::GET,
            &format!("projects/{id}/tasks"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Adds a task, or a subtask when `parent_task_id` is set.
    ///
    /// # Errors
    ///
    /// Returns an error when the task is invalid or the call is refused.
    pub async fn create_project_task(
        &self,
        id: Uuid,
        task: &ProjectTaskCreate,
        key: &str,
    ) -> Result<Created> {
        self.send(
            Method::POST,
            &format!("projects/{id}/tasks"),
            Some(key),
            Some(task),
        )
        .await
    }

    /// Updates one task.
    ///
    /// # Errors
    ///
    /// Returns an error when the patch is invalid or the call is refused.
    pub async fn update_project_task(
        &self,
        project_id: Uuid,
        task_id: Uuid,
        patch: &ProjectTaskPatch,
        key: &str,
    ) -> Result<ProjectTask> {
        self.send(
            Method::PATCH,
            &format!("projects/{project_id}/tasks/{task_id}"),
            Some(key),
            Some(patch),
        )
        .await
    }

    /// Records a blocker on a project.
    ///
    /// # Errors
    ///
    /// Returns an error when the entry is invalid or the call is refused.
    pub async fn create_blocker(
        &self,
        id: Uuid,
        entry: &ProjectEntryCreate,
        key: &str,
    ) -> Result<Created> {
        self.send(
            Method::POST,
            &format!("projects/{id}/blockers"),
            Some(key),
            Some(entry),
        )
        .await
    }

    /// Records a milestone update on a project.
    ///
    /// # Errors
    ///
    /// Returns an error when the entry is invalid or the call is refused.
    pub async fn create_update(
        &self,
        id: Uuid,
        entry: &ProjectEntryCreate,
        key: &str,
    ) -> Result<Created> {
        self.send(
            Method::POST,
            &format!("projects/{id}/updates"),
            Some(key),
            Some(entry),
        )
        .await
    }

    /// Completes a project. This is the only way a project becomes
    /// `completed`.
    ///
    /// # Errors
    ///
    /// Returns an error when the project cannot be completed.
    pub async fn complete_project(
        &self,
        id: Uuid,
        entry: &ProjectEntryCreate,
        key: &str,
    ) -> Result<Created> {
        self.send(
            Method::POST,
            &format!("projects/{id}/completion"),
            Some(key),
            Some(entry),
        )
        .await
    }

    // ---- notifications -----------------------------------------------

    /// Reads the caller's webhook endpoint and list-wide subscription.
    ///
    /// # Errors
    ///
    /// Returns an error when the call is refused.
    pub async fn notification_settings(&self) -> Result<NotificationSettings> {
        self.send(Method::GET, "notification-settings", None, None::<&()>)
            .await
    }

    /// Replaces the caller's webhook endpoint and list-wide subscription.
    ///
    /// # Errors
    ///
    /// Returns an error when the version does not match or the settings are
    /// invalid.
    pub async fn set_notification_settings(
        &self,
        settings: &NotificationSettingsUpdate,
        expected_version: i64,
        key: &str,
    ) -> Result<NotificationSettings> {
        let request = self
            .request(Method::PUT, "notification-settings")?
            .header("idempotency-key", key)
            .header(reqwest::header::IF_MATCH, format!("\"{expected_version}\""))
            .json(settings);
        self.execute(request).await
    }

    // ---- testing environments ----------------------------------------

    /// Lists the organization's testing environments.
    ///
    /// # Errors
    ///
    /// Returns an error when testing environments are not configured on this
    /// deployment.
    pub async fn testing_environments(&self) -> Result<Vec<TestingEnvironment>> {
        self.send(Method::GET, "testing/environments", None, None::<&()>)
            .await
    }

    /// Creates a testing environment and returns its one-time root key.
    ///
    /// # Errors
    ///
    /// Returns an error when the IAM pairing is unusable or the call is
    /// refused.
    pub async fn create_testing_environment(
        &self,
        input: &TestingEnvironmentCreate,
    ) -> Result<TestingEnvironmentWithKey> {
        self.send(Method::POST, "testing/environments", None, Some(input))
            .await
    }

    /// Reads one testing environment.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment does not exist.
    pub async fn testing_environment(&self, id: Uuid) -> Result<TestingEnvironment> {
        self.send(
            Method::GET,
            &format!("testing/environments/{id}"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Discloses an environment's current root key.
    ///
    /// # Errors
    ///
    /// Returns an error unless the caller created the environment or
    /// administers the organization.
    pub async fn testing_environment_key(&self, id: Uuid) -> Result<TestingKey> {
        self.send(
            Method::GET,
            &format!("testing/environments/{id}/key"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Issues a new root key, revoking the previous one immediately.
    ///
    /// # Errors
    ///
    /// Returns an error unless the caller created the environment or
    /// administers the organization.
    pub async fn rotate_testing_environment_key(&self, id: Uuid) -> Result<TestingKey> {
        self.send(
            Method::POST,
            &format!("testing/environments/{id}/key/rotate"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Empties an environment, keeping it usable under the same key.
    ///
    /// This is a key-holder's operation: the client must carry the
    /// environment's key, set through [`Client::with_test_key`].
    ///
    /// # Errors
    ///
    /// Returns an error when the key does not open this environment.
    pub async fn clean_testing_environment(&self, id: Uuid) -> Result<()> {
        self.send_empty(
            Method::POST,
            &format!("testing/environments/{id}/clean"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Deletes an environment. Its key stops working at once, and the
    /// environment stays recoverable for the published window.
    ///
    /// # Errors
    ///
    /// Returns an error unless the caller created the environment or
    /// administers the organization.
    pub async fn delete_testing_environment(&self, id: Uuid) -> Result<()> {
        self.send_empty(
            Method::DELETE,
            &format!("testing/environments/{id}"),
            None,
            None::<&()>,
        )
        .await
    }

    /// Restores a deleted environment and issues a new root key, because
    /// deletion destroyed the previous one.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment was already destroyed.
    pub async fn restore_testing_environment(&self, id: Uuid) -> Result<TestingKey> {
        self.send(
            Method::POST,
            &format!("testing/environments/{id}/restore"),
            None,
            None::<&()>,
        )
        .await
    }

    // ---- transport ---------------------------------------------------

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        let url = self
            .base
            .join(path)
            .map_err(|error| Error::Configuration(error.to_string()))?;
        let mut request = self.http.request(method, url);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(org_id) = &self.org_id {
            request = request.header("x-org-id", org_id);
        }
        if let Some(key) = &self.test_key {
            request = request.header(TEST_KEY_HEADER, key);
        }
        Ok(request)
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        idempotency_key: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<T> {
        let mut request = self.request(method, path)?;
        if let Some(key) = idempotency_key {
            request = request.header("idempotency-key", key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.execute(request).await
    }

    async fn send_empty(
        &self,
        method: Method,
        path: &str,
        idempotency_key: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<()> {
        let mut request = self.request(method, path)?;
        if let Some(key) = idempotency_key {
            request = request.header("idempotency-key", key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        self.maintain().await;
        Self::error_for(response).await.map(|_| ())
    }

    async fn execute<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let response = request.send().await?;
        // Maintenance runs after the response is in hand, so it can neither
        // delay nor fail the caller's request.
        self.maintain().await;
        let body = Self::error_for(response).await?;
        // A 204 carries no body; a caller asking for `()` still succeeds.
        if body.is_null() {
            return serde_json::from_value(Value::Null).map_err(Error::Decode);
        }
        serde_json::from_value(body).map_err(Error::Decode)
    }

    async fn error_for(response: reqwest::Response) -> Result<Value> {
        let status = response.status();
        let request_id = header(&response, "x-request-id");
        let retry_after = header(&response, "retry-after");
        if status == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let text = response.text().await?;
        let body: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or_else(|_| json!({ "message": text }))
        };
        if status.is_success() {
            return Ok(body);
        }
        Err(Error::Api {
            status: status.as_u16(),
            code: body
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or_else(|| status.canonical_reason().unwrap_or("error"))
                .to_owned(),
            body: Box::new(body),
            request_id,
            retry_after,
        })
    }
}

impl Client {
    /// Runs a self-maintenance pass when one is due.
    async fn maintain(&self) {
        if self.update == UpdatePolicy::Disabled {
            self.record(UpdateStatus::Disabled);
            return;
        }
        // Claim the slot before doing any work, so concurrent requests do not
        // each start their own check.
        let due = match self.maintenance.lock() {
            Ok(mut state) => {
                let due = state
                    .last_check
                    .is_none_or(|last| last.elapsed() >= update::CHECK_INTERVAL);
                if due {
                    state.last_check = Some(Instant::now());
                }
                due
            }
            Err(_) => false,
        };
        if !due {
            return;
        }
        let status = update::maintain(self.manifest.clone()).await;
        self.record(status);
    }

    fn record(&self, status: UpdateStatus) {
        if let Ok(mut state) = self.maintenance.lock() {
            state.status = status;
        }
    }
}

fn header(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{Client, Error};

    #[test]
    fn a_bare_origin_becomes_the_versioned_api_base() -> Result<(), Error> {
        let client = Client::new("https://backend.commit.teamofsilicons.com")?;
        assert_eq!(
            client.base_url().as_str(),
            "https://backend.commit.teamofsilicons.com/api/v1/"
        );
        Ok(())
    }

    #[test]
    fn an_explicit_base_is_preserved() -> Result<(), Error> {
        let client = Client::new("https://commit.example/api/v1")?;
        assert_eq!(client.base_url().as_str(), "https://commit.example/api/v1/");
        Ok(())
    }

    #[test]
    fn plain_http_is_confined_to_loopback() {
        assert!(Client::new("http://127.0.0.1:8080").is_ok());
        assert!(Client::new("http://localhost:8080").is_ok());
        assert!(matches!(
            Client::new("http://commit.example"),
            Err(Error::Configuration(_))
        ));
    }

    #[test]
    fn a_testing_key_must_have_the_published_shape() -> Result<(), Error> {
        let client = Client::new("https://commit.example")?;
        assert!(client.clone().with_test_key("A".repeat(32)).is_ok());
        assert!(client.clone().with_test_key("too-short").is_err());
        assert!(
            client
                .with_test_key(format!("{}-", "A".repeat(31)))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn debug_never_prints_a_credential() -> Result<(), Error> {
        let client = Client::new("https://commit.example")?
            .with_auth("oat_secret_value", "acme")
            .with_test_key("A".repeat(32))?;
        let rendered = format!("{client:?}");
        assert!(!rendered.contains("oat_secret_value"));
        assert!(!rendered.contains(&"A".repeat(32)));
        assert!(rendered.contains("acme"));
        Ok(())
    }

    #[test]
    fn retryability_follows_the_status() {
        let error = Error::Api {
            status: 503,
            code: "unavailable".into(),
            body: Box::new(serde_json::Value::Null),
            request_id: None,
            retry_after: None,
        };
        assert!(error.retryable());

        let error = Error::Api {
            status: 409,
            code: "conflict".into(),
            body: Box::new(serde_json::Value::Null),
            request_id: None,
            retry_after: None,
        };
        assert!(!error.retryable());
    }
}
