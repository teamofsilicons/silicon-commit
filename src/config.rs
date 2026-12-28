//! Typed runtime configuration loaded from environment variables.

use std::{
    env,
    net::SocketAddr,
    num::{NonZeroU16, NonZeroU32, NonZeroUsize},
    str::FromStr,
    time::Duration,
};

use secrecy::{ExposeSecret as _, SecretString};
use silicon_commit_client::endpoints;
use thiserror::Error;
use url::Url;

/// Fully validated settings for one unprivileged runtime process.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Process role for which these settings were loaded.
    pub(crate) runtime_profile: RuntimeProfile,
    /// Runtime safety policy.
    pub environment: RuntimeEnvironment,
    /// HTTP listener and middleware policy.
    pub server: ServerSettings,
    /// PostgreSQL pool configuration.
    pub database: DatabaseSettings,
    /// Silicon platform service adapters.
    pub integrations: IntegrationSettings,
    /// Domain input limits.
    pub limits: LimitSettings,
    /// Durable outbox processing policy.
    pub worker: WorkerSettings,
    /// How email leaves; `None` outside the worker.
    pub email: Option<EmailSettings>,
    /// `COMMIT_REPORT_RECIPIENTS`: who gets bug reports by email. Only the API reads it. Without
    /// anybody, reports are saved but not emailed.
    pub report_recipients: Vec<String>,
    /// Structured tracing filter.
    pub log_filter: String,
}

/// Minimal settings accepted by the privileged migration command.
#[derive(Clone, Debug)]
pub struct MigrationSettings {
    /// Runtime safety policy.
    pub environment: RuntimeEnvironment,
    /// Privileged migration database pool configuration.
    pub database: DatabaseSettings,
    /// Exact PostgreSQL role that must own every Commit schema object.
    pub schema_owner: String,
    /// Whose rights to set after the migrations. `None`: an administrator does it with
    /// `deploy/postgres_runtime_grants.sql`.
    pub runtime_roles: Option<RuntimeRoles>,
    /// Structured tracing filter.
    pub log_filter: String,
}

/// The database users of the API and of the worker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeRoles {
    /// Used by the API.
    pub api: String,
    /// Used by the worker.
    pub worker: String,
}

/// Deployment environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeEnvironment {
    /// Developer workstation.
    Development,
    /// Automated test process.
    Test,
    /// Deployed production process.
    Production,
}

/// Process-specific configuration capability set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeProfile {
    /// HTTP API and Silicon Accounts capability set.
    Api,
    /// Outbox worker capability set.
    Worker,
}

/// Listener and request middleware policy.
#[derive(Clone, Debug)]
pub struct ServerSettings {
    /// Address on which the API listens.
    pub bind_addr: SocketAddr,
    /// Canonical externally visible API base URL.
    pub public_base_url: Url,
    /// Exact origin restriction for this bearer API; empty permits standalone interface origins.
    pub cors_allowed_origins: Vec<Url>,
    /// Maximum request processing duration.
    pub request_timeout: Duration,
    /// Maximum accepted request body size.
    pub max_body_bytes: usize,
    /// Maximum concurrent in-flight requests per replica.
    pub concurrency_limit: usize,
    /// How long the API still takes requests after it was asked to stop, while `/readyz`
    /// already answers 503. Part of `shutdown_timeout`.
    pub shutdown_delay: Duration,
    /// Graceful shutdown deadline, counted from the request to stop.
    pub shutdown_timeout: Duration,
}

/// PostgreSQL connection-pool policy.
#[derive(Clone, Debug)]
pub struct DatabaseSettings {
    /// PostgreSQL URL, never emitted through logs.
    pub url: SecretString,
    /// Maximum open connections per process.
    pub max_connections: NonZeroU32,
    /// Minimum idle connections per process.
    pub min_connections: u32,
    /// Pool acquisition deadline.
    pub acquire_timeout: Duration,
    /// Database statement deadline.
    pub statement_timeout: Duration,
}

/// External Silicon service configuration.
#[derive(Clone, Debug)]
pub struct IntegrationSettings {
    /// Silicon Accounts: sign-in verification, account lookups, proofs and webhooks.
    pub accounts: AccountsSettings,
    /// Outbound connect deadline.
    pub connect_timeout: Duration,
    /// Outbound request deadline.
    pub request_timeout: Duration,
    /// Maximum accepted provider response body.
    pub max_response_bytes: usize,
}

/// Silicon Accounts settings for the API process.
#[derive(Clone, Debug)]
pub struct AccountsSettings {
    /// Every access token's `iss` must equal this exactly. `None` until it is read from the
    /// backend's `/.well-known/openid-configuration`; never derived from the backend address.
    pub issuer: Option<String>,
    /// `SILICON_ACCOUNTS_URL`: the pages a Carbon signs in on. `None` until it is read from the
    /// same document.
    pub pages_url: Option<Url>,
    /// `SILICON_ACCOUNTS_BACKEND_URL`: where Commit calls Silicon Accounts.
    pub backend_url: Url,
    /// `COMMIT_APP_ID`: Commit's app id at Silicon Accounts; tokens must carry it as `aud`.
    pub app_id: String,
    /// `COMMIT_APP_SECRET`: Commit's app secret (API only).
    pub app_secret: Option<SecretString>,
    /// `COMMIT_ACCOUNTS_WEBHOOK_SECRET`: the `whsec_…` secret Accounts signs Commit's webhook with.
    pub webhook_secret: Option<SecretString>,
    /// `COMMIT_PROOF_ISSUERS`: which apps may act for an account, per scope.
    pub proof_issuers: ProofIssuers,
}

/// Per-scope allow-list of apps whose User verification proofs Commit accepts.
///
/// Parsed from `COMMIT_PROOF_ISSUERS`: comma-separated `scope=app_id` entries;
/// `*=app_id` allows that app for every scope Commit honours. Empty denies every proof.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProofIssuers {
    entries: Vec<(String, String)>,
}

impl ProofIssuers {
    /// Parses and validates the allow-list against the scopes Commit honours.
    ///
    /// # Errors
    ///
    /// Returns a precise message for a malformed entry, an unknown scope or an invalid app id.
    pub fn parse(raw: &str, known_scopes: &[&str]) -> Result<Self, String> {
        let mut entries = Vec::new();
        for entry in raw
            .split([',', '\n', ' ', '\t'])
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            let Some((scope, app)) = entry.split_once('=') else {
                return Err(format!(
                    "entry `{entry}` is not scope=app_id (example: commit.todos.list=interface, or *=interface for every scope)"
                ));
            };
            let (scope, app) = (scope.trim(), app.trim());
            if scope != "*" && !known_scopes.contains(&scope) {
                return Err(format!(
                    "`{scope}` is not a scope Commit honours; use one of: {}, or *",
                    known_scopes.join(", ")
                ));
            }
            if app.is_empty()
                || app.len() > 80
                || !app.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'-' | b'_')
                })
            {
                return Err(format!(
                    "`{app}` is not an app id (lowercase letters, digits, - and _, at most 80 characters)"
                ));
            }
            let pair = (scope.to_owned(), app.to_owned());
            if !entries.contains(&pair) {
                entries.push(pair);
            }
        }
        Ok(Self { entries })
    }

    /// Whether `issuing_app` may act for an account with `scope`.
    #[must_use]
    pub fn allows(&self, scope: &str, issuing_app: &str) -> bool {
        self.entries.iter().any(|(allowed_scope, app)| {
            app == issuing_app && (allowed_scope == "*" || allowed_scope == scope)
        })
    }

    /// True when no proof is accepted at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Defensive domain input limits.
#[derive(Clone, Debug)]
pub struct LimitSettings {
    /// Maximum Unicode scalar count for a title.
    pub title_chars: NonZeroUsize,
    /// Maximum Unicode scalar count for a project name.
    pub project_name_chars: NonZeroUsize,
    /// Maximum Unicode scalar count for a description.
    pub description_chars: NonZeroUsize,
    /// Maximum Unicode scalar count for a note.
    pub note_chars: NonZeroUsize,
    /// Maximum attachments on one todo.
    pub attachments_per_todo: NonZeroUsize,
    /// Maximum current participants on one project.
    pub participants_per_project: NonZeroUsize,
    /// Idempotency response retention.
    pub idempotency_ttl: Duration,
}

/// How the worker sends email.
#[derive(Clone, Debug)]
pub struct EmailSettings {
    /// `COMMIT_POSTMARK_SERVER_TOKEN`. Without it no email leaves and each try counts as failed.
    pub token: Option<SecretString>,
    /// Where messages are posted: Postmark, or a stand-in in tests.
    pub endpoint: Url,
}

/// Outbox worker policy.
#[derive(Clone, Debug)]
pub struct WorkerSettings {
    /// Where the worker answers `/healthz` and `/readyz`; `None` answers nowhere.
    pub health_addr: Option<SocketAddr>,
    /// Maximum events recovered or considered in one database batch.
    pub batch_size: NonZeroUsize,
    /// Maximum webhook requests executing concurrently in one worker replica. Each holds a
    /// database connection, so the worker lowers it when the pool is too small.
    pub delivery_concurrency: NonZeroUsize,
    /// Delay between empty polls.
    pub poll_interval: Duration,
    /// Exclusive claim duration.
    pub lease_duration: Duration,
    /// Maximum delivery attempts before dead-lettering.
    pub max_attempts: NonZeroU16,
    /// Maximum retry delay.
    pub max_retry_delay: Duration,
    /// Delay between retention-maintenance passes.
    pub maintenance_interval: Duration,
    /// Maximum rows affected by each individual maintenance statement.
    pub maintenance_batch_size: NonZeroUsize,
    /// Delay before deleted todo content is purged.
    pub todo_tombstone_retention: Duration,
    /// Retention for audit events and todo activity metadata.
    pub audit_retention: Duration,
    /// Retention for delivered outbox rows.
    pub delivered_outbox_retention: Duration,
    /// Retention for dead-lettered outbox rows.
    pub dead_letter_outbox_retention: Duration,
}

/// Redacted configuration loading failure.
#[derive(Debug, Error)]
pub enum SettingsError {
    /// A required environment variable is absent.
    #[error("required environment variable {0} is missing")]
    Missing(&'static str),
    /// A value is malformed or violates runtime policy.
    #[error("invalid environment variable {name}: {reason}")]
    Invalid {
        /// Variable name.
        name: &'static str,
        /// Redacted failure reason.
        reason: String,
    },
}

impl Settings {
    /// Loads and validates settings for the HTTP API process.
    ///
    /// # Errors
    ///
    /// Returns a redacted error for missing, malformed, or unsafe API settings.
    pub fn from_env_for_api() -> Result<Self, SettingsError> {
        Self::load_from_env(RuntimeProfile::Api)
    }

    /// Loads and validates settings for the outbox worker process.
    ///
    /// Silicon Accounts, authentication, and HTTP-listener environment variables
    /// are deliberately not read by this profile.
    ///
    /// # Errors
    ///
    /// Returns a redacted error for missing, malformed, or unsafe worker
    /// settings.
    pub fn from_env_for_worker() -> Result<Self, SettingsError> {
        Self::load_from_env(RuntimeProfile::Worker)
    }

    fn load_from_env(runtime_profile: RuntimeProfile) -> Result<Self, SettingsError> {
        let environment_value = optional("COMMIT_ENVIRONMENT");
        let environment = environment_from_value(environment_value.as_deref())?;
        let database = DatabaseSettings::runtime(environment, runtime_profile)?;
        let server = match runtime_profile {
            RuntimeProfile::Api => load_api_server_settings(environment)?,
            RuntimeProfile::Worker => inactive_server_settings()?,
        };
        let integrations = load_integrations(runtime_profile)?;
        validate_integrations(runtime_profile, environment, &integrations)?;

        let limits = LimitSettings {
            title_chars: parse_or("COMMIT_MAX_TITLE_CHARS", "500")?,
            project_name_chars: parse_or("COMMIT_MAX_PROJECT_NAME_CHARS", "200")?,
            description_chars: parse_or("COMMIT_MAX_DESCRIPTION_CHARS", "20000")?,
            note_chars: parse_or("COMMIT_MAX_NOTE_CHARS", "20000")?,
            attachments_per_todo: parse_or("COMMIT_MAX_ATTACHMENTS_PER_TODO", "20")?,
            participants_per_project: parse_or("COMMIT_MAX_PROJECT_PARTICIPANTS", "100")?,
            idempotency_ttl: duration_secs("COMMIT_IDEMPOTENCY_TTL_SECONDS", 86_400)?,
        };
        validate_domain_limit_caps(&limits)?;

        let worker = WorkerSettings {
            health_addr: optional("COMMIT_WORKER_BIND_ADDR")
                .map(|_| parse_or("COMMIT_WORKER_BIND_ADDR", ""))
                .transpose()?,
            batch_size: parse_or("COMMIT_WORKER_BATCH_SIZE", "100")?,
            delivery_concurrency: parse_or("COMMIT_WORKER_DELIVERY_CONCURRENCY", "2")?,
            poll_interval: duration_millis("COMMIT_WORKER_POLL_INTERVAL_MS", 1_000)?,
            lease_duration: duration_secs("COMMIT_WORKER_LEASE_SECONDS", 30)?,
            max_attempts: parse_or("COMMIT_WORKER_MAX_ATTEMPTS", "12")?,
            max_retry_delay: duration_secs("COMMIT_WORKER_MAX_RETRY_SECONDS", 3_600)?,
            maintenance_interval: duration_secs("COMMIT_MAINTENANCE_INTERVAL_SECONDS", 3_600)?,
            maintenance_batch_size: parse_or("COMMIT_MAINTENANCE_BATCH_SIZE", "1000")?,
            todo_tombstone_retention: duration_secs(
                "COMMIT_TODO_TOMBSTONE_RETENTION_SECONDS",
                3_888_000,
            )?,
            audit_retention: duration_secs("COMMIT_AUDIT_RETENTION_SECONDS", 220_752_000)?,
            delivered_outbox_retention: duration_secs(
                "COMMIT_DELIVERED_OUTBOX_RETENTION_SECONDS",
                2_592_000,
            )?,
            dead_letter_outbox_retention: duration_secs(
                "COMMIT_DEAD_LETTER_OUTBOX_RETENTION_SECONDS",
                7_776_000,
            )?,
        };
        validate_worker_settings(&limits, &worker, integrations.request_timeout)?;
        let email = match runtime_profile {
            // The API never sends email and never reads the credential for it.
            RuntimeProfile::Api => None,
            RuntimeProfile::Worker => Some(load_email_settings(environment, optional)?),
        };
        let report_recipients = match runtime_profile {
            RuntimeProfile::Api => load_report_recipients(optional)?,
            RuntimeProfile::Worker => Vec::new(),
        };

        Ok(Self {
            runtime_profile,
            environment,
            server,
            database,
            integrations,
            limits,
            worker,
            email,
            report_recipients,
            log_filter: value_or("COMMIT_LOG", "silicon_commit=info,tower_http=info"),
        })
    }
}

/// Postmark's address. Only a test process may post its messages to another one.
fn load_email_settings(
    environment: RuntimeEnvironment,
    get: impl Fn(&'static str) -> Option<String>,
) -> Result<EmailSettings, SettingsError> {
    const TEST_ENDPOINT: &str = "COMMIT_TEST_EMAIL_URL";
    const POSTMARK: &str = "https://api.postmarkapp.com/email";
    let endpoint = get(TEST_ENDPOINT);
    if endpoint.is_some() && environment != RuntimeEnvironment::Test {
        return Err(invalid(
            TEST_ENDPOINT,
            "is only for tests: it needs COMMIT_ENVIRONMENT=test",
        ));
    }
    let endpoint = Url::parse(endpoint.as_deref().unwrap_or(POSTMARK))
        .map_err(|error| invalid(TEST_ENDPOINT, error.to_string()))?;
    Ok(EmailSettings {
        token: get("COMMIT_POSTMARK_SERVER_TOKEN").map(SecretString::from),
        endpoint,
    })
}

/// Who gets bug reports, separated by commas. These are private addresses, so an error names only
/// the place of a wrong one.
fn load_report_recipients(
    get: impl Fn(&'static str) -> Option<String>,
) -> Result<Vec<String>, SettingsError> {
    const NAME: &str = "COMMIT_REPORT_RECIPIENTS";
    /// Postmark refuses a message to more.
    const MOST: usize = 50;
    let recipients: Vec<String> = get(NAME)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|address| !address.is_empty())
        .map(str::to_owned)
        .collect();
    if recipients.len() > MOST {
        return Err(invalid(NAME, format!("must name at most {MOST} addresses")));
    }
    for (index, address) in recipients.iter().enumerate() {
        let plain = !address
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, ';' | '<' | '>'));
        let whole = address.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty() && !host.is_empty() && !host.contains('@')
        });
        if !(plain && whole) {
            return Err(invalid(
                NAME,
                format!("entry {} is not a plain email address", index + 1),
            ));
        }
    }
    Ok(recipients)
}

fn load_api_server_settings(
    environment: RuntimeEnvironment,
) -> Result<ServerSettings, SettingsError> {
    let settings = ServerSettings {
        bind_addr: parse_or("COMMIT_BIND_ADDR", "127.0.0.1:8080")?,
        public_base_url: load_public_base_url()?,
        cors_allowed_origins: parse_optional_origins("COMMIT_CORS_ALLOWED_ORIGINS")?,
        request_timeout: duration_secs("COMMIT_REQUEST_TIMEOUT_SECONDS", 15)?,
        max_body_bytes: parse_or("COMMIT_MAX_BODY_BYTES", "1048576")?,
        concurrency_limit: parse_or("COMMIT_CONCURRENCY_LIMIT", "1024")?,
        shutdown_delay: Duration::from_secs(parse_or("COMMIT_SHUTDOWN_DELAY_SECONDS", "5")?),
        shutdown_timeout: load_shutdown_timeout()?,
    };
    validate_shutdown(settings.shutdown_delay, settings.shutdown_timeout)?;
    validate_public_base_url(environment, &settings.public_base_url)?;
    for origin in &settings.cors_allowed_origins {
        if environment == RuntimeEnvironment::Production && origin.scheme() != "https" {
            return Err(invalid(
                "COMMIT_CORS_ALLOWED_ORIGINS",
                "production origins must use HTTPS",
            ));
        }
    }
    if settings.concurrency_limit == 0 {
        return Err(invalid("COMMIT_CONCURRENCY_LIMIT", "must be positive"));
    }
    if settings.max_body_bytes == 0 {
        return Err(invalid("COMMIT_MAX_BODY_BYTES", "must be positive"));
    }
    Ok(settings)
}

fn inactive_server_settings() -> Result<ServerSettings, SettingsError> {
    Ok(ServerSettings {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        public_base_url: parse_url_value(
            "SILICON_COMMIT_BACKEND_URL",
            "http://unused.invalid/api/v1/",
        )?,
        cors_allowed_origins: Vec::new(),
        request_timeout: Duration::from_secs(15),
        max_body_bytes: 1,
        concurrency_limit: 1,
        // Nobody waits for the worker to be taken out of a load balancer.
        shutdown_delay: Duration::ZERO,
        shutdown_timeout: load_shutdown_timeout()?,
    })
}

/// Everything a process does after it was asked to stop fits into this. A pod is killed after
/// 30 seconds.
fn load_shutdown_timeout() -> Result<Duration, SettingsError> {
    duration_secs("COMMIT_SHUTDOWN_TIMEOUT_SECONDS", 25)
}

fn validate_shutdown(delay: Duration, timeout: Duration) -> Result<(), SettingsError> {
    if delay >= timeout {
        return Err(invalid(
            "COMMIT_SHUTDOWN_DELAY_SECONDS",
            "must be lower than COMMIT_SHUTDOWN_TIMEOUT_SECONDS, which includes it",
        ));
    }
    Ok(())
}

fn load_integrations(
    runtime_profile: RuntimeProfile,
) -> Result<IntegrationSettings, SettingsError> {
    let accounts = match runtime_profile {
        RuntimeProfile::Api => load_accounts_settings()?,
        // The worker never calls Silicon Accounts and never reads its credentials.
        RuntimeProfile::Worker => AccountsSettings {
            issuer: None,
            pages_url: None,
            backend_url: parse_url_value("SILICON_ACCOUNTS_BACKEND_URL", "http://unused.invalid/")?,
            app_id: DEFAULT_APP_ID.to_owned(),
            app_secret: None,
            webhook_secret: None,
            proof_issuers: ProofIssuers::default(),
        },
    };

    Ok(IntegrationSettings {
        accounts,
        connect_timeout: duration_millis("COMMIT_PROVIDER_CONNECT_TIMEOUT_MS", 1_000)?,
        request_timeout: duration_secs("COMMIT_PROVIDER_TIMEOUT_SECONDS", 5)?,
        max_response_bytes: parse_or("COMMIT_PROVIDER_MAX_RESPONSE_BYTES", "1048576")?,
    })
}

/// Commit's app id at Silicon Accounts.
pub const DEFAULT_APP_ID: &str = "commit";

/// Environment variables Commit no longer reads: the earlier names of its addresses (now
/// `SILICON_<APP>_BACKEND_URL`), the IAM/Honeycomb era's, and the removed telemetry's.
const RETIRED_VARIABLES: [&str; 19] = [
    "ACCOUNTS_URL",
    "ACCOUNTS_API_URL",
    "COMMIT_PUBLIC_BASE_URL",
    "COMMIT_CONTACTS_URL",
    "COMMIT_ORGANIZATIONS_URL",
    "COMMIT_AUTH_MODE",
    "COMMIT_IAM_BASE_URL",
    "COMMIT_IAM_APP_ID",
    "COMMIT_IAM_APP_SECRET",
    "COMMIT_IAM_AUDIENCE",
    "COMMIT_WEBHOOK_SIGNING_SECRET",
    "COMMIT_WEBHOOK_KEY_VERSION",
    "COMMIT_HONEYCOMB_SERVICE_TOKEN",
    "COMMIT_HONEYCOMB_URL",
    "COMMIT_TEST_ENVIRONMENT_ENCRYPTION_KEY",
    "COMMIT_TEST_KEY",
    "COMMIT_TELEMETRY",
    "COMMIT_TELEMETRY_TABLE_KEY",
    "COMMIT_TELEMETRY_HOME",
];

/// Names of retired variables that are still set, so the process can say so at boot.
#[must_use]
pub fn retired_variables_still_set() -> Vec<&'static str> {
    RETIRED_VARIABLES
        .into_iter()
        .filter(|name| optional(name).is_some())
        .collect()
}

fn load_accounts_settings() -> Result<AccountsSettings, SettingsError> {
    let AccountsAddresses {
        backend_url,
        issuer,
        pages_url,
    } = accounts_addresses(optional)?;
    let app_id = value_or("COMMIT_APP_ID", DEFAULT_APP_ID);
    if app_id.is_empty()
        || app_id.len() > 80
        || !app_id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
    {
        return Err(invalid(
            "COMMIT_APP_ID",
            "must be an app id: lowercase letters, digits, - and _ (Commit's is commit)",
        ));
    }
    let proof_issuers = ProofIssuers::parse(
        &value_or("COMMIT_PROOF_ISSUERS", ""),
        crate::application::scopes::ALL,
    )
    .map_err(|reason| invalid("COMMIT_PROOF_ISSUERS", reason))?;
    Ok(AccountsSettings {
        issuer,
        pages_url,
        backend_url,
        app_id,
        app_secret: optional_secret("COMMIT_APP_SECRET"),
        webhook_secret: optional_secret("COMMIT_ACCOUNTS_WEBHOOK_SECRET"),
        proof_issuers,
    })
}

/// Where Silicon Accounts is, as far as the environment says.
struct AccountsAddresses {
    backend_url: Url,
    issuer: Option<String>,
    pages_url: Option<Url>,
}

/// Works out the Silicon Accounts addresses from the environment (`get` reads one variable).
///
/// `SILICON_ACCOUNTS_BACKEND_URL` alone is enough for any Silicon Accounts: what it leaves
/// open is read from that backend at start.
fn accounts_addresses(
    get: impl Fn(&'static str) -> Option<String>,
) -> Result<AccountsAddresses, SettingsError> {
    let address = |name, default: Option<&str>| {
        get(name)
            .as_deref()
            .or(default)
            .map(|value| parse_accounts_origin(name, value))
            .transpose()
    };
    let backend_url = match address(endpoints::ACCOUNTS_BACKEND_ENV, None)? {
        Some(url) => url,
        None => parse_accounts_origin(
            endpoints::ACCOUNTS_BACKEND_ENV,
            endpoints::ACCOUNTS_BACKEND_URL,
        )?,
    };
    let hosted = endpoints::is_hosted_accounts(backend_url.as_str());
    Ok(AccountsAddresses {
        backend_url,
        issuer: hosted.then(|| endpoints::ACCOUNTS_ISSUER.to_owned()),
        pages_url: address(
            endpoints::ACCOUNTS_ENV,
            hosted.then_some(endpoints::ACCOUNTS_URL),
        )?,
    })
}

/// The Silicon Accounts backend the environment names, for the commands that only call it.
///
/// # Errors
///
/// Returns an error naming the variable whose value is not a usable Silicon Accounts address.
pub fn accounts_backend_url() -> Result<Url, SettingsError> {
    accounts_addresses(optional).map(|addresses| addresses.backend_url)
}

/// An Accounts origin: https, or plain http only on this machine (the local Accounts stack).
pub(crate) fn parse_accounts_origin(name: &'static str, value: &str) -> Result<Url, SettingsError> {
    let url = Url::parse(value).map_err(|error| {
        invalid(
            name,
            format!(
                "`{value}` is not a URL ({error}); use an origin such as {}",
                endpoints::ACCOUNTS_BACKEND_URL
            ),
        )
    })?;
    if url.cannot_be_a_base()
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid(
            name,
            "must be an origin with an optional path prefix, without credentials, query or fragment",
        ));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback(&url) => Ok(url),
        "http" => Err(invalid(
            name,
            "must use https; plain http is accepted only for localhost, *.localhost and loopback addresses (a local Accounts stack)",
        )),
        other => Err(invalid(name, format!("must use https, not {other}"))),
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let domain = domain.to_ascii_lowercase();
            domain == "localhost" || domain.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn validate_domain_limit_caps(limits: &LimitSettings) -> Result<(), SettingsError> {
    const PUBLIC_CONTRACT_CAPS: [(&str, usize); 6] = [
        ("COMMIT_MAX_TITLE_CHARS", 500),
        ("COMMIT_MAX_PROJECT_NAME_CHARS", 200),
        ("COMMIT_MAX_DESCRIPTION_CHARS", 20_000),
        ("COMMIT_MAX_NOTE_CHARS", 20_000),
        ("COMMIT_MAX_ATTACHMENTS_PER_TODO", 20),
        ("COMMIT_MAX_PROJECT_PARTICIPANTS", 100),
    ];
    let configured = [
        limits.title_chars,
        limits.project_name_chars,
        limits.description_chars,
        limits.note_chars,
        limits.attachments_per_todo,
        limits.participants_per_project,
    ];

    for ((name, maximum), actual) in PUBLIC_CONTRACT_CAPS.into_iter().zip(configured) {
        if actual.get() > maximum {
            return Err(invalid(
                name,
                format!("must not exceed the public API limit of {maximum}"),
            ));
        }
    }
    Ok(())
}

fn validate_worker_settings(
    limits: &LimitSettings,
    worker: &WorkerSettings,
    provider_request_timeout: Duration,
) -> Result<(), SettingsError> {
    const MAX_DATABASE_BATCH_SIZE: usize = 10_000;
    const MAX_DELIVERY_CONCURRENCY: usize = 256;
    const MIN_IDEMPOTENCY_TTL: Duration = Duration::from_hours(24);
    const MIN_DELIVERED_OUTBOX_RETENTION: Duration = Duration::from_hours(720);
    const MIN_DEAD_LETTER_OUTBOX_RETENTION: Duration = Duration::from_hours(2_160);

    if limits.idempotency_ttl < MIN_IDEMPOTENCY_TTL {
        return Err(invalid(
            "COMMIT_IDEMPOTENCY_TTL_SECONDS",
            "must preserve the public 24-hour replay guarantee",
        ));
    }
    if limits.idempotency_ttl > worker.todo_tombstone_retention {
        return Err(invalid(
            "COMMIT_IDEMPOTENCY_TTL_SECONDS",
            "must not exceed COMMIT_TODO_TOMBSTONE_RETENTION_SECONDS",
        ));
    }
    if worker.delivered_outbox_retention < MIN_DELIVERED_OUTBOX_RETENTION {
        return Err(invalid(
            "COMMIT_DELIVERED_OUTBOX_RETENTION_SECONDS",
            "must preserve the 30-day terminal-event evidence minimum",
        ));
    }
    if worker.dead_letter_outbox_retention < MIN_DEAD_LETTER_OUTBOX_RETENTION {
        return Err(invalid(
            "COMMIT_DEAD_LETTER_OUTBOX_RETENTION_SECONDS",
            "must preserve the 90-day failed-event evidence minimum",
        ));
    }
    if worker.lease_duration <= provider_request_timeout {
        return Err(invalid(
            "COMMIT_WORKER_LEASE_SECONDS",
            "must exceed COMMIT_PROVIDER_TIMEOUT_SECONDS",
        ));
    }
    for (name, quantity) in [
        (
            "COMMIT_IDEMPOTENCY_TTL_SECONDS",
            limits.idempotency_ttl.as_millis(),
        ),
        (
            "COMMIT_WORKER_LEASE_SECONDS",
            u128::from(worker.lease_duration.as_secs()),
        ),
        (
            "COMMIT_WORKER_MAX_RETRY_SECONDS",
            worker.max_retry_delay.as_millis(),
        ),
        (
            "COMMIT_TODO_TOMBSTONE_RETENTION_SECONDS",
            u128::from(worker.todo_tombstone_retention.as_secs()),
        ),
        (
            "COMMIT_AUDIT_RETENTION_SECONDS",
            u128::from(worker.audit_retention.as_secs()),
        ),
        (
            "COMMIT_DELIVERED_OUTBOX_RETENTION_SECONDS",
            u128::from(worker.delivered_outbox_retention.as_secs()),
        ),
        (
            "COMMIT_DEAD_LETTER_OUTBOX_RETENTION_SECONDS",
            u128::from(worker.dead_letter_outbox_retention.as_secs()),
        ),
    ] {
        validate_i64_quantity(name, quantity)?;
    }
    for (name, batch_size) in [
        ("COMMIT_WORKER_BATCH_SIZE", worker.batch_size),
        (
            "COMMIT_MAINTENANCE_BATCH_SIZE",
            worker.maintenance_batch_size,
        ),
    ] {
        if batch_size.get() > MAX_DATABASE_BATCH_SIZE {
            return Err(invalid(
                name,
                format!("must not exceed {MAX_DATABASE_BATCH_SIZE}"),
            ));
        }
    }
    if worker.delivery_concurrency.get() > MAX_DELIVERY_CONCURRENCY {
        return Err(invalid(
            "COMMIT_WORKER_DELIVERY_CONCURRENCY",
            format!("must not exceed {MAX_DELIVERY_CONCURRENCY}"),
        ));
    }
    Ok(())
}

fn validate_i64_quantity(name: &'static str, quantity: u128) -> Result<(), SettingsError> {
    if quantity > i64::MAX as u128 {
        return Err(invalid(name, "is too large for PostgreSQL"));
    }
    Ok(())
}

impl LimitSettings {
    /// Converts runtime limits into the pure domain validation policy.
    #[must_use]
    pub fn domain_limits(&self) -> crate::domain::DomainLimits {
        crate::domain::DomainLimits {
            title_chars: self.title_chars.get(),
            project_name_chars: self.project_name_chars.get(),
            description_chars: self.description_chars.get(),
            note_chars: self.note_chars.get(),
            attachments_per_todo: self.attachments_per_todo.get(),
            participants_per_project: self.participants_per_project.get(),
        }
    }
}

impl MigrationSettings {
    /// Loads only configuration required by the migration binary.
    ///
    /// # Errors
    ///
    /// Returns a redacted error for missing, malformed, or unsafe settings.
    pub fn from_env() -> Result<Self, SettingsError> {
        let environment_value = optional("COMMIT_ENVIRONMENT");
        let environment = environment_from_value(environment_value.as_deref())?;
        let url = required("COMMIT_MIGRATOR_DATABASE_URL")?;
        let schema_owner = required("COMMIT_SCHEMA_OWNER")?;
        validate_database_transport(environment, &url, "COMMIT_MIGRATOR_DATABASE_URL")?;
        let database = DatabaseSettings {
            url: SecretString::from(url),
            max_connections: parse_or("COMMIT_MIGRATOR_DATABASE_MAX_CONNECTIONS", "2")?,
            min_connections: 0,
            acquire_timeout: duration_secs("COMMIT_DATABASE_ACQUIRE_TIMEOUT_SECONDS", 3)?,
            statement_timeout: duration_secs("COMMIT_MIGRATION_STATEMENT_TIMEOUT_SECONDS", 300)?,
        };
        validate_i64_quantity(
            "COMMIT_MIGRATION_STATEMENT_TIMEOUT_SECONDS",
            database.statement_timeout.as_millis(),
        )?;
        Ok(Self {
            environment,
            database,
            schema_owner,
            runtime_roles: load_runtime_roles(optional)?,
            log_filter: value_or("COMMIT_LOG", "silicon_commit=info"),
        })
    }
}

/// The address of the program's own database user, and the variable it came from. The API also has
/// a name of its own for it, so that one list of secrets can hold the addresses of several users.
fn runtime_database_url(
    profile: RuntimeProfile,
    get: impl Fn(&'static str) -> Option<String>,
) -> Result<(&'static str, String), SettingsError> {
    const SHARED: &str = "COMMIT_DATABASE_URL";
    let own = match profile {
        RuntimeProfile::Api => Some("COMMIT_API_DATABASE_URL"),
        RuntimeProfile::Worker => None,
    };
    own.into_iter()
        .chain([SHARED])
        .find_map(|name| get(name).map(|url| (name, url)))
        .ok_or(SettingsError::Missing(SHARED))
}

/// Both names or none (`get` reads one variable).
fn load_runtime_roles(
    get: impl Fn(&'static str) -> Option<String>,
) -> Result<Option<RuntimeRoles>, SettingsError> {
    const API: &str = "COMMIT_API_DATABASE_ROLE";
    const WORKER: &str = "COMMIT_WORKER_DATABASE_ROLE";
    match (get(API), get(WORKER)) {
        (Some(api), Some(worker)) => Ok(Some(RuntimeRoles { api, worker })),
        (None, None) => Ok(None),
        (Some(_), None) => Err(SettingsError::Missing(WORKER)),
        (None, Some(_)) => Err(SettingsError::Missing(API)),
    }
}

impl DatabaseSettings {
    fn runtime(
        environment: RuntimeEnvironment,
        profile: RuntimeProfile,
    ) -> Result<Self, SettingsError> {
        let (name, url) = runtime_database_url(profile, optional)?;
        validate_database_transport(environment, &url, name)?;
        let settings = Self {
            url: SecretString::from(url),
            max_connections: parse_or("COMMIT_DATABASE_MAX_CONNECTIONS", "5")?,
            min_connections: parse_or("COMMIT_DATABASE_MIN_CONNECTIONS", "1")?,
            acquire_timeout: duration_secs("COMMIT_DATABASE_ACQUIRE_TIMEOUT_SECONDS", 3)?,
            statement_timeout: duration_secs("COMMIT_DATABASE_STATEMENT_TIMEOUT_SECONDS", 10)?,
        };
        if settings.min_connections >= settings.max_connections.get() {
            return Err(invalid(
                "COMMIT_DATABASE_MIN_CONNECTIONS",
                "must be lower than COMMIT_DATABASE_MAX_CONNECTIONS",
            ));
        }
        validate_i64_quantity(
            "COMMIT_DATABASE_STATEMENT_TIMEOUT_SECONDS",
            settings.statement_timeout.as_millis(),
        )?;
        Ok(settings)
    }
}

fn validate_integrations(
    runtime_profile: RuntimeProfile,
    environment: RuntimeEnvironment,
    integrations: &IntegrationSettings,
) -> Result<(), SettingsError> {
    if integrations.max_response_bytes == 0 {
        return Err(invalid(
            "COMMIT_PROVIDER_MAX_RESPONSE_BYTES",
            "must be positive",
        ));
    }

    match runtime_profile {
        RuntimeProfile::Api => validate_api_integrations(environment, integrations),
        RuntimeProfile::Worker => {
            let _ = environment;
            let _ = integrations;
            Ok(())
        }
    }
}

fn validate_api_integrations(
    environment: RuntimeEnvironment,
    integrations: &IntegrationSettings,
) -> Result<(), SettingsError> {
    let accounts = &integrations.accounts;
    if accounts.app_secret.is_none() {
        return Err(SettingsError::Missing("COMMIT_APP_SECRET"));
    }
    if environment == RuntimeEnvironment::Production {
        let issuer = accounts.issuer.as_deref().map(Url::parse);
        for (name, https) in [
            (
                "SILICON_ACCOUNTS_BACKEND_URL",
                issuer.is_none_or(|url| url.is_ok_and(|url| url.scheme() == "https")),
            ),
            (
                "SILICON_ACCOUNTS_URL",
                accounts
                    .pages_url
                    .as_ref()
                    .is_none_or(|url| url.scheme() == "https"),
            ),
            (
                "SILICON_ACCOUNTS_BACKEND_URL",
                accounts.backend_url.scheme() == "https",
            ),
        ] {
            if !https {
                return Err(invalid(name, "production requires https"));
            }
        }
        if accounts.webhook_secret.is_none() {
            return Err(SettingsError::Missing("COMMIT_ACCOUNTS_WEBHOOK_SECRET"));
        }
    }
    if let Some(secret) = &accounts.webhook_secret
        && !secret.expose_secret().starts_with("whsec_")
    {
        return Err(invalid(
            "COMMIT_ACCOUNTS_WEBHOOK_SECRET",
            "must be the whsec_… value Silicon Accounts generated for Commit's webhook",
        ));
    }
    Ok(())
}

fn parse_optional_origins(name: &'static str) -> Result<Vec<Url>, SettingsError> {
    let Some(raw) = optional(name) else {
        return Ok(Vec::new());
    };
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            let url = Url::parse(value).map_err(|error| invalid(name, error.to_string()))?;
            if url.path() != "/"
                || url.query().is_some()
                || url.fragment().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || !matches!(url.scheme(), "http" | "https")
            {
                return Err(invalid(name, "each value must be an HTTP(S) origin"));
            }
            Ok(url)
        })
        .collect()
}

fn validate_database_transport(
    environment: RuntimeEnvironment,
    value: &str,
    name: &'static str,
) -> Result<(), SettingsError> {
    let url = Url::parse(value).map_err(|error| invalid(name, error.to_string()))?;
    if !matches!(url.scheme(), "postgres" | "postgresql") {
        return Err(invalid(name, "must use postgres:// or postgresql://"));
    }

    let mut ssl_mode = None;
    for (key, value) in url.query_pairs() {
        if matches!(key.as_ref(), "sslmode" | "ssl-mode")
            && ssl_mode
                .replace(value.as_ref().to_ascii_lowercase())
                .is_some()
        {
            return Err(invalid(
                name,
                "must contain at most one sslmode or ssl-mode parameter",
            ));
        }
    }
    if let Some(mode) = ssl_mode.as_deref()
        && !matches!(
            mode,
            "disable" | "allow" | "prefer" | "require" | "verify-ca" | "verify-full"
        )
    {
        return Err(invalid(name, "contains an unsupported TLS mode"));
    }
    if environment == RuntimeEnvironment::Production && ssl_mode.as_deref() != Some("verify-full") {
        return Err(invalid(
            name,
            "production connections require exactly one sslmode=verify-full or ssl-mode=verify-full parameter",
        ));
    }
    Ok(())
}

/// `SILICON_COMMIT_BACKEND_URL`, this backend's own origin, else a local address.
fn load_public_base_url() -> Result<Url, SettingsError> {
    const NAME: &str = endpoints::COMMIT_BACKEND_ENV;
    public_base_url_of(NAME, &value_or(NAME, "http://127.0.0.1:8080"))
}

fn public_base_url_of(name: &'static str, origin: &str) -> Result<Url, SettingsError> {
    let url = parse_url_value(name, origin)?;
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(
            name,
            "must be Commit's backend origin, without a path, query or fragment",
        ));
    }
    url.join("/api/v1/")
        .map_err(|error| invalid(name, error.to_string()))
}

fn validate_public_base_url(
    environment: RuntimeEnvironment,
    url: &Url,
) -> Result<(), SettingsError> {
    const NAME: &str = "SILICON_COMMIT_BACKEND_URL";
    validate_http_url(environment, url, NAME)?;
    if url.path() != "/api/v1/" || url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(
            NAME,
            "must use the exact /api/v1/ path without a query or fragment",
        ));
    }
    Ok(())
}

fn validate_http_url(
    environment: RuntimeEnvironment,
    url: &Url,
    name: &'static str,
) -> Result<(), SettingsError> {
    if url.cannot_be_a_base()
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid(name, "must be an absolute URL without credentials"));
    }
    if environment == RuntimeEnvironment::Production && url.scheme() != "https" {
        return Err(invalid(name, "production URLs must use HTTPS"));
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid(name, "must use HTTP or HTTPS"));
    }
    Ok(())
}

fn parse_url_value(name: &'static str, value: &str) -> Result<Url, SettingsError> {
    let mut url = Url::parse(value).map_err(|error| invalid(name, error.to_string()))?;
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

fn duration_secs(name: &'static str, default: u64) -> Result<Duration, SettingsError> {
    let seconds = parse_or(name, &default.to_string())?;
    if seconds == 0 {
        return Err(invalid(name, "must be positive"));
    }
    Ok(Duration::from_secs(seconds))
}

fn duration_millis(name: &'static str, default: u64) -> Result<Duration, SettingsError> {
    let milliseconds = parse_or(name, &default.to_string())?;
    if milliseconds == 0 {
        return Err(invalid(name, "must be positive"));
    }
    Ok(Duration::from_millis(milliseconds))
}

fn required(name: &'static str) -> Result<String, SettingsError> {
    optional(name).ok_or(SettingsError::Missing(name))
}

fn environment_from_value(value: Option<&str>) -> Result<RuntimeEnvironment, SettingsError> {
    value
        .ok_or(SettingsError::Missing("COMMIT_ENVIRONMENT"))?
        .parse()
        .map_err(|error: &'static str| invalid("COMMIT_ENVIRONMENT", error))
}

fn optional(name: &'static str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn optional_secret(name: &'static str) -> Option<SecretString> {
    optional(name).map(SecretString::from)
}

fn value_or(name: &'static str, default: &str) -> String {
    optional(name).unwrap_or_else(|| default.to_owned())
}

fn parse_or<T>(name: &'static str, default: &str) -> Result<T, SettingsError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    value_or(name, default)
        .parse()
        .map_err(|error: T::Err| invalid(name, error.to_string()))
}

fn invalid(name: &'static str, reason: impl Into<String>) -> SettingsError {
    SettingsError::Invalid {
        name,
        reason: reason.into(),
    }
}

impl FromStr for RuntimeEnvironment {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "development" | "dev" => Ok(Self::Development),
            "test" => Ok(Self::Test),
            "production" | "prod" => Ok(Self::Production),
            _ => Err("expected development, test, or production"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroUsize, time::Duration};

    use secrecy::SecretString;
    use url::Url;

    use super::{
        AccountsSettings, IntegrationSettings, LimitSettings, ProofIssuers, RETIRED_VARIABLES,
        RuntimeEnvironment, RuntimeProfile, RuntimeRoles, SettingsError, WorkerSettings,
        accounts_addresses, environment_from_value, load_email_settings, load_report_recipients,
        load_runtime_roles, parse_accounts_origin, parse_url_value, public_base_url_of,
        runtime_database_url, validate_database_transport, validate_domain_limit_caps,
        validate_i64_quantity, validate_integrations, validate_public_base_url, validate_shutdown,
        validate_worker_settings,
    };

    #[test]
    fn parses_closed_environment_values() {
        assert_eq!("prod".parse(), Ok(RuntimeEnvironment::Production));
        assert_eq!("test".parse(), Ok(RuntimeEnvironment::Test));
        assert!("staging".parse::<RuntimeEnvironment>().is_err());
        assert!(matches!(
            environment_from_value(None),
            Err(SettingsError::Missing("COMMIT_ENVIRONMENT"))
        ));
    }

    #[test]
    fn api_profile_requires_the_app_secret_and_a_production_webhook_secret() {
        let mut integrations = integration_settings();
        assert!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Production,
                &integrations,
            )
            .is_ok()
        );

        integrations.accounts.webhook_secret = None;
        assert!(matches!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Production,
                &integrations,
            ),
            Err(SettingsError::Missing("COMMIT_ACCOUNTS_WEBHOOK_SECRET"))
        ));
        assert!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Development,
                &integrations,
            )
            .is_ok()
        );

        integrations.accounts.app_secret = None;
        assert!(matches!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Development,
                &integrations,
            ),
            Err(SettingsError::Missing("COMMIT_APP_SECRET"))
        ));
    }

    #[test]
    fn the_api_prefers_the_address_with_its_own_name() {
        let named = |profile, names: &'static [&'static str]| {
            runtime_database_url(profile, move |name| {
                names.contains(&name).then(|| name.to_owned())
            })
            .map(|(name, _)| name)
            .ok()
        };
        let both = &["COMMIT_DATABASE_URL", "COMMIT_API_DATABASE_URL"];
        assert_eq!(
            named(RuntimeProfile::Api, both),
            Some("COMMIT_API_DATABASE_URL")
        );
        assert_eq!(
            named(RuntimeProfile::Worker, both),
            Some("COMMIT_DATABASE_URL")
        );
        assert_eq!(
            named(RuntimeProfile::Api, &["COMMIT_DATABASE_URL"]),
            Some("COMMIT_DATABASE_URL")
        );
        assert_eq!(
            named(RuntimeProfile::Worker, &["COMMIT_API_DATABASE_URL"]),
            None
        );
    }

    #[test]
    fn the_runtime_users_are_named_together() {
        let named = |names: &'static [&'static str]| {
            load_runtime_roles(move |name| names.contains(&name).then(|| name.to_lowercase()))
        };
        assert!(matches!(named(&[]), Ok(None)));
        assert!(matches!(
            named(&["COMMIT_API_DATABASE_ROLE"]),
            Err(SettingsError::Missing("COMMIT_WORKER_DATABASE_ROLE"))
        ));
        assert!(matches!(
            named(&["COMMIT_WORKER_DATABASE_ROLE"]),
            Err(SettingsError::Missing("COMMIT_API_DATABASE_ROLE"))
        ));
        assert!(matches!(
            named(&["COMMIT_API_DATABASE_ROLE", "COMMIT_WORKER_DATABASE_ROLE"]),
            Ok(Some(RuntimeRoles { api, worker }))
                if api == "commit_api_database_role" && worker == "commit_worker_database_role"
        ));
    }

    #[test]
    fn only_a_test_process_may_send_email_to_another_address() {
        let elsewhere = |name: &'static str| {
            (name == "COMMIT_TEST_EMAIL_URL").then(|| "https://mail.test/email".to_owned())
        };
        for refused in [
            RuntimeEnvironment::Production,
            RuntimeEnvironment::Development,
        ] {
            assert!(matches!(
                load_email_settings(refused, elsewhere),
                Err(SettingsError::Invalid {
                    name: "COMMIT_TEST_EMAIL_URL",
                    ..
                })
            ));
        }
        let test = load_email_settings(RuntimeEnvironment::Test, elsewhere);
        assert!(test.is_ok_and(|email| email.endpoint.host_str() == Some("mail.test")));
        let normal = load_email_settings(RuntimeEnvironment::Production, |_| None);
        assert!(normal.is_ok_and(|email| {
            email.token.is_none() && email.endpoint.host_str() == Some("api.postmarkapp.com")
        }));
    }

    #[test]
    fn bug_reports_go_to_the_addresses_in_the_settings() {
        let load = |value: &'static str| {
            load_report_recipients(|name| {
                (name == "COMMIT_REPORT_RECIPIENTS").then(|| value.to_owned())
            })
        };
        assert!(
            load(" one@example.test, ,two@example.test ")
                .is_ok_and(|all| all == ["one@example.test", "two@example.test"])
        );
        assert!(load(",").is_ok_and(|all| all.is_empty()));
        assert!(load_report_recipients(|_| None).is_ok_and(|all| all.is_empty()));
        for wrong in [
            "one@example.test,secret-name",
            "one@example.test,secret-name@",
            "one@example.test,@secret-name",
            "one@example.test,secret name@example.test",
            "one@example.test,secret-name@example.test;two@example.test",
            "one@example.test,secret-name <two@example.test>",
        ] {
            let error = load(wrong).err().map(|error| error.to_string());
            assert!(
                error.as_deref().is_some_and(|text| {
                    text.contains("COMMIT_REPORT_RECIPIENTS")
                        && text.contains("entry 2")
                        && !text.contains("secret-name")
                }),
                "{error:?}"
            );
        }
        let many = vec!["one@example.test"; 51].join(",");
        assert!(load_report_recipients(|_| Some(many.clone())).is_err());
    }

    #[test]
    fn the_shutdown_delay_must_fit_into_the_whole_shutdown() {
        let seconds = Duration::from_secs;
        assert!(validate_shutdown(seconds(5), seconds(25)).is_ok());
        assert!(validate_shutdown(Duration::ZERO, seconds(1)).is_ok());
        assert!(validate_shutdown(seconds(25), seconds(25)).is_err());
    }

    /// `.env.example` is where people look a setting up, so it names every one the code reads.
    #[test]
    fn the_example_lists_every_setting() {
        let example = include_str!("../.env.example");
        let read = include_str!("config.rs")
            .split('"')
            .chain(include_str!("../client/src/endpoints.rs").split('"'))
            .filter(|name| name.starts_with("COMMIT_") || name.starts_with("SILICON_"))
            .filter(|name| {
                !name.ends_with('_')
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
            })
            .filter(|name| !RETIRED_VARIABLES.contains(name));
        for name in read {
            assert!(example.contains(&format!("{name}=")), "{name} is missing");
        }
    }

    #[test]
    fn webhook_secret_must_be_an_accounts_whsec_value() {
        let mut integrations = integration_settings();
        integrations.accounts.webhook_secret = Some(SecretString::from("plain-secret"));
        let error = validate_integrations(
            RuntimeProfile::Api,
            RuntimeEnvironment::Development,
            &integrations,
        );
        assert!(matches!(
            error,
            Err(SettingsError::Invalid {
                name: "COMMIT_ACCOUNTS_WEBHOOK_SECRET",
                ..
            })
        ));
    }

    #[test]
    fn worker_profile_requires_no_external_service_credentials() {
        let mut integrations = integration_settings();
        integrations.accounts.app_secret = None;
        integrations.accounts.webhook_secret = None;
        assert!(
            validate_integrations(
                RuntimeProfile::Worker,
                RuntimeEnvironment::Production,
                &integrations,
            )
            .is_ok()
        );
    }

    #[test]
    fn accounts_origins_allow_plain_http_only_on_this_machine() {
        for local in [
            "http://localhost:9590",
            "http://127.0.0.1:9589",
            "http://accounts.localhost:8590",
            "http://[::1]:9590",
        ] {
            assert!(
                parse_accounts_origin("SILICON_ACCOUNTS_BACKEND_URL", local).is_ok(),
                "{local}"
            );
        }
        assert!(
            parse_accounts_origin(
                "SILICON_ACCOUNTS_BACKEND_URL",
                "https://accounts.teamofsilicons.com"
            )
            .is_ok()
        );
        let remote = parse_accounts_origin(
            "SILICON_ACCOUNTS_BACKEND_URL",
            "http://accounts.example.com",
        );
        assert!(matches!(
            remote,
            Err(SettingsError::Invalid { name: "SILICON_ACCOUNTS_BACKEND_URL", ref reason }) if reason.contains("plain http is accepted only for localhost")
        ));
        assert!(
            parse_accounts_origin(
                "SILICON_ACCOUNTS_BACKEND_URL",
                "https://user:pw@accounts.example.com"
            )
            .is_err()
        );
        assert!(parse_accounts_origin("SILICON_ACCOUNTS_BACKEND_URL", "not a url").is_err());
    }

    #[test]
    fn production_rejects_a_loopback_accounts_url() {
        let mut integrations = integration_settings();
        integrations.accounts.issuer = Some("http://localhost:9590".to_owned());
        assert!(matches!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Production,
                &integrations,
            ),
            Err(SettingsError::Invalid {
                name: "SILICON_ACCOUNTS_BACKEND_URL",
                ..
            })
        ));
        let mut integrations = integration_settings();
        integrations.accounts.backend_url = url("http://localhost:9589");
        assert!(matches!(
            validate_integrations(
                RuntimeProfile::Api,
                RuntimeEnvironment::Production,
                &integrations,
            ),
            Err(SettingsError::Invalid {
                name: "SILICON_ACCOUNTS_BACKEND_URL",
                ..
            })
        ));
    }

    /// The addresses for an environment: backend, issuer and pages (`-` when left to discovery).
    fn addresses(set: &[(&str, &str)]) -> Result<[String; 3], SettingsError> {
        let get = |name: &'static str| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        let found = accounts_addresses(get)?;
        let text = |url: &Url| url.as_str().trim_end_matches('/').to_owned();
        Ok([
            text(&found.backend_url),
            found.issuer.unwrap_or_else(|| "-".to_owned()),
            found
                .pages_url
                .as_ref()
                .map_or_else(|| "-".to_owned(), text),
        ])
    }

    #[test]
    fn the_accounts_backend_address_is_enough_and_the_rest_is_left_to_discovery() {
        const PAGES: &str = "https://accounts.teamofsilicons.com";
        const BACKEND: &str = "https://backend.accounts.teamofsilicons.com";
        const OWN: &str = "https://backend.accounts.example.org";
        const OWN_PAGES: &str = "https://accounts.example.org";
        type Case<'a> = (&'a [(&'a str, &'a str)], [&'a str; 3]);
        let cases: [Case<'_>; 5] = [
            // Nothing set: the hosted Silicon Accounts, whose issuer is not its backend address.
            (&[], [BACKEND, PAGES, PAGES]),
            (
                &[("SILICON_ACCOUNTS_BACKEND_URL", BACKEND)],
                [BACKEND, PAGES, PAGES],
            ),
            (&[("SILICON_ACCOUNTS_BACKEND_URL", OWN)], [OWN, "-", "-"]),
            (
                &[
                    ("SILICON_ACCOUNTS_BACKEND_URL", OWN),
                    ("SILICON_ACCOUNTS_URL", OWN_PAGES),
                ],
                [OWN, "-", OWN_PAGES],
            ),
            // The names from before are not read any more.
            (
                &[("ACCOUNTS_URL", OWN_PAGES), ("ACCOUNTS_API_URL", OWN)],
                [BACKEND, PAGES, PAGES],
            ),
        ];
        for (set, expected) in cases {
            let found = addresses(set).unwrap_or_else(|error| panic!("{set:?}: {error}"));
            assert_eq!(found, expected.map(str::to_owned), "{set:?}");
        }
        assert!(matches!(
            addresses(&[(
                "SILICON_ACCOUNTS_BACKEND_URL",
                "http://accounts.example.org"
            )]),
            Err(SettingsError::Invalid {
                name: "SILICON_ACCOUNTS_BACKEND_URL",
                ..
            })
        ));
    }

    #[test]
    fn the_backend_origin_gives_the_public_api_address() {
        const NAME: &str = "SILICON_COMMIT_BACKEND_URL";
        for given in [
            "https://backend.commit.teamofsilicons.com",
            "https://backend.commit.teamofsilicons.com/",
        ] {
            let found = public_base_url_of(NAME, given);
            assert!(
                found.is_ok_and(|url| {
                    url.as_str() == "https://backend.commit.teamofsilicons.com/api/v1/"
                }),
                "{given}"
            );
        }
        for refused in [
            "https://backend.commit.teamofsilicons.com/api/v1/",
            "https://backend.commit.teamofsilicons.com?x=1",
            "backend.commit.teamofsilicons.com",
        ] {
            assert!(public_base_url_of(NAME, refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn proof_issuers_are_per_scope_and_default_to_deny() {
        let known = ["commit.todos.list", "commit.todos.create"];
        let empty = ProofIssuers::parse("", &known);
        assert!(empty.as_ref().is_ok_and(ProofIssuers::is_empty));
        assert!(empty.is_ok_and(|issuers| !issuers.allows("commit.todos.list", "interface")));

        let parsed = ProofIssuers::parse("commit.todos.list=interface, *=remind", &known);
        assert!(
            parsed
                .as_ref()
                .is_ok_and(|issuers| issuers.allows("commit.todos.list", "interface"))
        );
        assert!(
            parsed
                .as_ref()
                .is_ok_and(|issuers| !issuers.allows("commit.todos.create", "interface"))
        );
        assert!(parsed.is_ok_and(|issuers| issuers.allows("commit.todos.create", "remind")));

        let unknown = ProofIssuers::parse("commit.todo.list=interface", &known);
        assert!(unknown.is_err_and(|reason| reason.contains("is not a scope Commit honours")));
        assert!(ProofIssuers::parse("commit.todos.list", &known).is_err());
        assert!(ProofIssuers::parse("commit.todos.list=Interface!", &known).is_err());
    }

    #[test]
    fn production_database_tls_mode_is_secure_and_unambiguous() {
        for query in ["sslmode=verify-full", "ssl-mode=VERIFY-FULL"] {
            let database_url = format!("postgres://commit@db/commit?{query}");
            assert!(
                validate_database_transport(
                    RuntimeEnvironment::Production,
                    &database_url,
                    "TEST_DATABASE_URL",
                )
                .is_ok(),
                "expected {query} to be accepted"
            );
        }

        for query in [
            "",
            "sslmode=disable",
            "sslmode=prefer",
            "sslmode=require",
            "sslmode=verify-ca",
            "sslmode=unknown",
            "sslmode=require&sslmode=disable",
            "sslmode=require&ssl-mode=disable",
            "ssl-mode=require&sslmode=verify-full",
        ] {
            let database_url = if query.is_empty() {
                "postgres://commit@db/commit".to_owned()
            } else {
                format!("postgres://commit@db/commit?{query}")
            };
            assert!(
                validate_database_transport(
                    RuntimeEnvironment::Production,
                    &database_url,
                    "TEST_DATABASE_URL",
                )
                .is_err(),
                "expected {query:?} to be rejected"
            );
        }
    }

    #[test]
    fn nonproduction_database_urls_still_reject_ambiguous_tls_modes() {
        assert!(
            validate_database_transport(
                RuntimeEnvironment::Development,
                "postgres://commit@db/commit",
                "TEST_DATABASE_URL",
            )
            .is_ok()
        );
        for query in [
            "sslmode=unknown",
            "sslmode=disable&sslmode=require",
            "sslmode=disable&ssl-mode=require",
        ] {
            let database_url = format!("postgres://commit@db/commit?{query}");
            assert!(
                validate_database_transport(
                    RuntimeEnvironment::Development,
                    &database_url,
                    "TEST_DATABASE_URL",
                )
                .is_err()
            );
        }
    }

    #[test]
    fn public_base_url_is_the_canonical_api_mount() {
        let canonical = parse_url_value(
            "SILICON_COMMIT_BACKEND_URL",
            "https://commit.example/api/v1",
        );
        assert!(canonical.as_ref().is_ok_and(|url| {
            validate_public_base_url(RuntimeEnvironment::Production, url).is_ok()
        }));

        for value in [
            "https://commit.example/",
            "https://commit.example/prefix/api/v1/",
            "https://commit.example/api/v2/",
            "https://commit.example/api/v1/?source=bad",
        ] {
            let url = parse_url_value("SILICON_COMMIT_BACKEND_URL", value);
            assert!(url.as_ref().is_ok_and(|url| {
                validate_public_base_url(RuntimeEnvironment::Production, url).is_err()
            }));
        }
    }

    #[test]
    fn rejects_runtime_limits_above_public_contract_caps() {
        let mut limits = limit_settings();
        assert!(validate_domain_limit_caps(&limits).is_ok());

        for (name, value) in [
            ("COMMIT_MAX_TITLE_CHARS", 501),
            ("COMMIT_MAX_PROJECT_NAME_CHARS", 201),
            ("COMMIT_MAX_DESCRIPTION_CHARS", 20_001),
            ("COMMIT_MAX_NOTE_CHARS", 20_001),
            ("COMMIT_MAX_ATTACHMENTS_PER_TODO", 21),
            ("COMMIT_MAX_PROJECT_PARTICIPANTS", 101),
        ] {
            limits = limit_settings();
            match name {
                "COMMIT_MAX_TITLE_CHARS" => limits.title_chars = nonzero(value),
                "COMMIT_MAX_PROJECT_NAME_CHARS" => {
                    limits.project_name_chars = nonzero(value);
                }
                "COMMIT_MAX_DESCRIPTION_CHARS" => limits.description_chars = nonzero(value),
                "COMMIT_MAX_NOTE_CHARS" => limits.note_chars = nonzero(value),
                "COMMIT_MAX_ATTACHMENTS_PER_TODO" => {
                    limits.attachments_per_todo = nonzero(value);
                }
                "COMMIT_MAX_PROJECT_PARTICIPANTS" => {
                    limits.participants_per_project = nonzero(value);
                }
                _ => unreachable!("test table contains an unknown setting"),
            }
            assert!(matches!(
                validate_domain_limit_caps(&limits),
                Err(SettingsError::Invalid { name: actual, .. }) if actual == name
            ));
        }
    }

    #[test]
    fn constrains_idempotency_to_tombstone_retention() {
        let mut limits = limit_settings();
        let worker = worker_settings();
        limits.idempotency_ttl = worker.todo_tombstone_retention;
        assert!(validate_worker_settings(&limits, &worker, provider_timeout()).is_ok());

        limits.idempotency_ttl += Duration::from_secs(1);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_IDEMPOTENCY_TTL_SECONDS",
                ..
            })
        ));
        assert!("0".parse::<NonZeroUsize>().is_err());
    }

    #[test]
    fn preserves_the_public_idempotency_replay_window() {
        let mut limits = limit_settings();
        let worker = worker_settings();
        limits.idempotency_ttl = Duration::from_hours(24);
        assert!(validate_worker_settings(&limits, &worker, provider_timeout()).is_ok());

        limits.idempotency_ttl -= Duration::from_secs(1);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_IDEMPOTENCY_TTL_SECONDS",
                ..
            })
        ));
    }

    #[test]
    fn preserves_minimum_terminal_outbox_evidence_windows() {
        let limits = limit_settings();
        let mut worker = worker_settings();
        worker.delivered_outbox_retention = Duration::from_hours(720);
        worker.dead_letter_outbox_retention = Duration::from_hours(2_160);
        assert!(validate_worker_settings(&limits, &worker, provider_timeout()).is_ok());

        worker.delivered_outbox_retention -= Duration::from_secs(1);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_DELIVERED_OUTBOX_RETENTION_SECONDS",
                ..
            })
        ));

        worker = worker_settings();
        worker.dead_letter_outbox_retention -= Duration::from_secs(1);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_DEAD_LETTER_OUTBOX_RETENTION_SECONDS",
                ..
            })
        ));
    }

    #[test]
    fn bounds_worker_and_maintenance_batches() {
        let limits = limit_settings();
        let mut worker = worker_settings();

        worker.batch_size = nonzero(10_001);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_WORKER_BATCH_SIZE",
                ..
            })
        ));

        worker = worker_settings();
        worker.maintenance_batch_size = nonzero(10_001);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_MAINTENANCE_BATCH_SIZE",
                ..
            })
        ));

        worker = worker_settings();
        worker.delivery_concurrency = nonzero(257);
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_WORKER_DELIVERY_CONCURRENCY",
                ..
            })
        ));
    }

    #[test]
    fn lease_outlives_provider_request_and_database_quantities_fit_i64() {
        let limits = limit_settings();
        let mut worker = worker_settings();
        worker.lease_duration = provider_timeout();
        assert!(matches!(
            validate_worker_settings(&limits, &worker, provider_timeout()),
            Err(SettingsError::Invalid {
                name: "COMMIT_WORKER_LEASE_SECONDS",
                ..
            })
        ));

        assert!(validate_i64_quantity("TEST_DURATION", i64::MAX as u128).is_ok());
        assert!(matches!(
            validate_i64_quantity("TEST_DURATION", i64::MAX as u128 + 1),
            Err(SettingsError::Invalid {
                name: "TEST_DURATION",
                ..
            })
        ));
    }

    fn limit_settings() -> LimitSettings {
        LimitSettings {
            title_chars: nonzero(500),
            project_name_chars: nonzero(200),
            description_chars: nonzero(20_000),
            note_chars: nonzero(20_000),
            attachments_per_todo: nonzero(20),
            participants_per_project: nonzero(100),
            idempotency_ttl: Duration::from_hours(24),
        }
    }

    fn worker_settings() -> WorkerSettings {
        WorkerSettings {
            health_addr: None,
            batch_size: nonzero(100),
            delivery_concurrency: nonzero(16),
            poll_interval: Duration::from_secs(1),
            lease_duration: Duration::from_secs(30),
            max_attempts: std::num::NonZeroU16::MIN,
            max_retry_delay: Duration::from_hours(1),
            maintenance_interval: Duration::from_hours(1),
            maintenance_batch_size: nonzero(1_000),
            todo_tombstone_retention: Duration::from_hours(1_080),
            audit_retention: Duration::from_hours(61_320),
            delivered_outbox_retention: Duration::from_hours(720),
            dead_letter_outbox_retention: Duration::from_hours(2_160),
        }
    }

    fn integration_settings() -> IntegrationSettings {
        IntegrationSettings {
            accounts: AccountsSettings {
                issuer: Some("https://accounts.teamofsilicons.com".to_owned()),
                pages_url: Some(url("https://accounts.teamofsilicons.com/")),
                backend_url: url("https://backend.accounts.teamofsilicons.com/"),
                app_id: "commit".to_owned(),
                app_secret: Some(SecretString::from("sa_app_commit_test")),
                webhook_secret: Some(SecretString::from("whsec_test")),
                proof_issuers: ProofIssuers::default(),
            },
            connect_timeout: Duration::from_secs(1),
            request_timeout: provider_timeout(),
            max_response_bytes: 1_048_576,
        }
    }

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap_or_else(|error| panic!("test URL failed: {error}"))
    }

    fn nonzero(value: usize) -> NonZeroUsize {
        NonZeroUsize::new(value).unwrap_or(NonZeroUsize::MIN)
    }

    const fn provider_timeout() -> Duration {
        Duration::from_secs(5)
    }
}
