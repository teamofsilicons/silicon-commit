//! Control-record lifecycle and per-environment schema provisioning.

use std::sync::Arc;

use secrecy::SecretString;
use sqlx::{AssertSqlSafe, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    api::AppState,
    application::{
        notifications::NotificationSettingsService, ports::IdentityProvider,
        projects::ProjectService, todos::TodoService,
    },
    error::AppError,
    infrastructure::{clients::iam::IamClient, postgres},
};

use super::{
    TestingEnvironment, TestingRegistry, TestingRuntime, as_interval, key_digest, new_root_key,
    schema_name,
};

/// One advisory lock serializes every schema lifecycle operation.
///
/// A per-environment lock is not enough: replaying the privilege baseline
/// updates catalog rows that belong to the *role*, not to one schema, so two
/// environments provisioning at once collide with "tuple concurrently
/// updated". Provisioning happens on create and clean only, so serializing it
/// costs nothing worth measuring.
const SCHEMA_LIFECYCLE_LOCK: i64 = 0x0C07_7E57_0000_0001;

/// Migrations that exist only in the production control plane and must not be
/// replayed into a testing schema: the testing registry itself.
const CONTROL_PLANE_ONLY: &[i64] = &[17];

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

impl TestingRegistry {
    /// Lists the environments an organization owns.
    ///
    /// # Errors
    ///
    /// Returns an error when the control database is unavailable.
    pub async fn list_environments(
        &self,
        organization_id: Uuid,
        include_deleted: bool,
    ) -> Result<Vec<TestingEnvironment>, AppError> {
        Ok(sqlx::query_as(
            r#"
            SELECT *
            FROM commit.testing_environments
            WHERE organization_id = $1
              AND (status = 'active' OR ($2 AND status = 'deleted'))
            ORDER BY created_at DESC, environment_id DESC
            "#,
        )
        .bind(organization_id)
        .bind(include_deleted)
        .fetch_all(self.production())
        .await?)
    }

    /// Loads one environment owned by the caller's organization.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::NotFound`] when no such environment exists for that
    /// organization, which is also the answer for another tenant's UUID.
    pub async fn load(
        &self,
        environment_id: Uuid,
        organization_id: Uuid,
    ) -> Result<TestingEnvironment, AppError> {
        sqlx::query_as(
            r#"
            SELECT *
            FROM commit.testing_environments
            WHERE environment_id = $1
              AND organization_id = $2
            "#,
        )
        .bind(environment_id)
        .bind(organization_id)
        .fetch_optional(self.production())
        .await?
        .ok_or(AppError::NotFound)
    }

    /// Creates an environment and returns it with its one-time root key.
    ///
    /// # Errors
    ///
    /// Returns a validation error for an unusable IAM pairing, and a database
    /// error when the control record cannot be written.
    pub async fn create_environment(
        &self,
        input: CreateEnvironment,
    ) -> Result<(TestingEnvironment, SecretString), AppError> {
        let environment_id = Uuid::now_v7();
        let root_key = new_root_key();
        let digest = key_digest(secrecy::ExposeSecret::expose_secret(&root_key));

        let iam_key = self.encrypt(environment_id, "iam-key", &input.iam_environment_key)?;
        let iam_secret = self.encrypt(environment_id, "iam-app", &input.iam_app_secret)?;
        let webhook = input
            .iam_webhook_secret
            .as_ref()
            .map(|secret| self.encrypt(environment_id, "iam-webhook", secret))
            .transpose()?;
        let root_ciphertext = self.encrypt(environment_id, "root-key", &root_key)?;

        let mut transaction = self.production().begin().await?;
        // The control record is tenant-scoped, so the organization must be
        // projected before it can be referenced. A brand-new organization
        // whose very first action is creating a testing environment has no
        // projection yet.
        postgres::ensure_identity_projection(
            &mut transaction,
            crate::domain::OrganizationId::from_uuid(input.organization_id),
            &input.org_id.parse().map_err(|_| AppError::BadRequest {
                code: "invalid_org_id".into(),
            })?,
            input.creator_membership_id,
            &crate::domain::Actor::new(
                crate::domain::PrincipalId::from_uuid(input.creator_principal_id),
                input.creator_actor_type,
                input
                    .creator_actor_id
                    .parse()
                    .map_err(|_| AppError::BadRequest {
                        code: "invalid_actor_id".into(),
                    })?,
            ),
        )
        .await?;

        let environment: TestingEnvironment = sqlx::query_as(
            r#"
            INSERT INTO commit.testing_environments (
                environment_id,
                organization_id,
                org_id,
                creator_membership_id,
                creator_actor_type,
                creator_actor_id,
                name,
                description,
                iam_environment_id,
                iam_app_id,
                iam_environment_key_ciphertext,
                iam_app_secret_ciphertext,
                iam_webhook_secret_ciphertext,
                iam_webhook_key_version,
                root_key_digest,
                root_key_ciphertext,
                status
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, 'active')
            RETURNING *
            "#,
        )
        .bind(environment_id)
        .bind(input.organization_id)
        .bind(&input.org_id)
        .bind(input.creator_membership_id)
        .bind(input.creator_actor_type)
        .bind(&input.creator_actor_id)
        .bind(&input.name)
        .bind(input.description.as_deref())
        .bind(input.iam_environment_id)
        .bind(&input.iam_app_id)
        .bind(&iam_key)
        .bind(&iam_secret)
        .bind(webhook.as_deref())
        .bind(input.iam_webhook_key_version)
        .bind(digest.as_slice())
        .bind(&root_ciphertext)
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;

        // An environment must be empty and usable the moment it is returned,
        // so the schema is built before the caller ever sees the key.
        self.provision_schema(environment_id).await?;
        Ok((environment, root_key))
    }

    /// Issues a new root key, invalidating the previous one immediately.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment is not active or the control
    /// database is unavailable.
    pub async fn rotate_root_key(&self, environment_id: Uuid) -> Result<SecretString, AppError> {
        let root_key = new_root_key();
        let digest = key_digest(secrecy::ExposeSecret::expose_secret(&root_key));
        let ciphertext = self.encrypt(environment_id, "root-key", &root_key)?;
        let updated = sqlx::query(
            r#"
            UPDATE commit.testing_environments
            SET root_key_digest = $2,
                root_key_ciphertext = $3,
                version = version + 1,
                last_activity_at = transaction_timestamp()
            WHERE environment_id = $1
              AND status = 'active'
            "#,
        )
        .bind(environment_id)
        .bind(digest.as_slice())
        .bind(&ciphertext)
        .execute(self.production())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(AppError::NotFound);
        }
        // A cached runtime still answers to the old key until it is evicted.
        self.evict(environment_id).await;
        Ok(root_key)
    }

    /// Discloses the current root key to an authorized caller.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment is not active.
    pub async fn disclose_root_key(&self, environment_id: Uuid) -> Result<SecretString, AppError> {
        self.stored_root_key(environment_id).await
    }

    /// Empties an environment without destroying it.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment is not active or the schema
    /// cannot be rebuilt.
    pub async fn clean_environment(&self, environment_id: Uuid) -> Result<(), AppError> {
        self.evict(environment_id).await;
        let _guard = self.initialization.lock().await;
        let mut transaction = self.testing_pool().await?.begin().await?;
        Self::lock(&mut transaction, environment_id).await?;
        let schema = schema_name(environment_id);
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {schema}_private CASCADE"
        )))
        .execute(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM public.commit_testing_migrations WHERE schema_name = $1")
            .bind(&schema)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        self.provision_schema(environment_id).await?;

        sqlx::query(
            r#"
            UPDATE commit.testing_environments
            SET version = version + 1,
                last_activity_at = transaction_timestamp()
            WHERE environment_id = $1
              AND status = 'active'
            "#,
        )
        .bind(environment_id)
        .execute(self.production())
        .await?;
        Ok(())
    }

    /// Deletes an environment, revoking its key and starting the recovery
    /// window.
    ///
    /// # Errors
    ///
    /// Returns an error when the environment is not active.
    pub async fn delete_environment(&self, environment_id: Uuid) -> Result<(), AppError> {
        let purge_after = as_interval(self.settings().purge_after)?;
        let deleted = sqlx::query(
            r#"
            UPDATE commit.testing_environments
            SET status = 'deleted',
                root_key_digest = NULL,
                root_key_ciphertext = NULL,
                deleted_at = transaction_timestamp(),
                purge_after = transaction_timestamp() + $2,
                version = version + 1
            WHERE environment_id = $1
              AND status = 'active'
            "#,
        )
        .bind(environment_id)
        .bind(purge_after)
        .execute(self.production())
        .await?
        .rows_affected();
        if deleted == 0 {
            return Err(AppError::NotFound);
        }
        self.evict(environment_id).await;
        Ok(())
    }

    /// Restores a deleted environment that has not yet been purged, returning
    /// a fresh root key because deletion destroyed the previous one.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::NotFound`] when the environment was already purged.
    pub async fn restore_environment(
        &self,
        environment_id: Uuid,
    ) -> Result<SecretString, AppError> {
        let root_key = new_root_key();
        let digest = key_digest(secrecy::ExposeSecret::expose_secret(&root_key));
        let ciphertext = self.encrypt(environment_id, "root-key", &root_key)?;
        let restored = sqlx::query(
            r#"
            UPDATE commit.testing_environments
            SET status = 'active',
                root_key_digest = $2,
                root_key_ciphertext = $3,
                deleted_at = NULL,
                purge_after = NULL,
                version = version + 1,
                last_activity_at = transaction_timestamp()
            WHERE environment_id = $1
              AND status = 'deleted'
              AND purge_after > transaction_timestamp()
            "#,
        )
        .bind(environment_id)
        .bind(digest.as_slice())
        .bind(&ciphertext)
        .execute(self.production())
        .await?
        .rows_affected();
        if restored == 0 {
            return Err(AppError::NotFound);
        }
        Ok(root_key)
    }

    /// Destroys an environment's schema and control record permanently.
    ///
    /// # Errors
    ///
    /// Returns an error when either database is unavailable.
    pub async fn purge_environment(&self, environment_id: Uuid) -> Result<(), AppError> {
        self.evict(environment_id).await;
        let schema = schema_name(environment_id);
        let testing = self.testing_pool().await?;
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {schema}_private CASCADE"
        )))
        .execute(&testing)
        .await?;
        sqlx::query("DELETE FROM public.commit_testing_migrations WHERE schema_name = $1")
            .bind(&schema)
            .execute(&testing)
            .await?;
        sqlx::query("DELETE FROM commit.testing_environments WHERE environment_id = $1")
            .bind(environment_id)
            .execute(self.production())
            .await?;
        Ok(())
    }

    /// Deletes environments idle past the configured window and purges those
    /// whose recovery window has expired.
    ///
    /// # Errors
    ///
    /// Returns an error when the control database is unavailable.
    pub async fn run_retention(&self) -> Result<RetentionOutcome, AppError> {
        let idle_after = as_interval(self.settings().idle_deletion_after)?;
        let purge_after = as_interval(self.settings().purge_after)?;
        let idle: Vec<Uuid> = sqlx::query_scalar(
            r#"
            UPDATE commit.testing_environments
            SET status = 'deleted',
                root_key_digest = NULL,
                root_key_ciphertext = NULL,
                deleted_at = transaction_timestamp(),
                purge_after = transaction_timestamp() + $2,
                version = version + 1
            WHERE status = 'active'
              AND last_activity_at < transaction_timestamp() - $1
            RETURNING environment_id
            "#,
        )
        .bind(idle_after)
        .bind(purge_after)
        .fetch_all(self.production())
        .await?;
        for environment_id in &idle {
            self.evict(*environment_id).await;
        }

        let expired: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT environment_id
            FROM commit.testing_environments
            WHERE status = 'deleted'
              AND purge_after <= transaction_timestamp()
            "#,
        )
        .fetch_all(self.production())
        .await?;
        for environment_id in &expired {
            self.purge_environment(*environment_id).await?;
        }

        Ok(RetentionOutcome {
            deleted_for_idleness: idle.len(),
            purged: expired.len(),
        })
    }

    /// Builds, or reuses, the live runtime for one environment.
    pub(super) async fn state_for(
        &self,
        parent: &AppState,
        environment: &TestingEnvironment,
    ) -> Result<AppState, AppError> {
        let _guard = self.initialization.lock().await;
        {
            let mut runtimes = self.runtimes.lock().await;
            match runtimes.get(&environment.environment_id) {
                Some(runtime) if runtime.version == environment.version => {
                    return Ok(runtime.state.clone());
                }
                // A stale runtime holds a pool for a schema that a clean or a
                // key rotation has already replaced.
                Some(_) => {
                    if let Some(stale) = runtimes.remove(&environment.environment_id) {
                        stale.pool.close().await;
                    }
                }
                None => {}
            }
        }

        self.provision_schema(environment.environment_id).await?;
        let pool = postgres::connect_schema(
            &self.testing.database,
            "silicon-commit-testing",
            &schema_name(environment.environment_id),
        )
        .await
        .map_err(|_| AppError::ProviderUnavailable)?;

        let identity = self.identity_for(environment, pool.clone()).await?;
        let state = self.compose(parent, environment, pool.clone(), identity);
        self.runtimes.lock().await.insert(
            environment.environment_id,
            TestingRuntime {
                version: environment.version,
                state: state.clone(),
                pool,
            },
        );
        Ok(state)
    }

    async fn identity_for(
        &self,
        environment: &TestingEnvironment,
        pool: sqlx::PgPool,
    ) -> Result<Arc<IamClient>, AppError> {
        let mut settings = self.settings.integrations.iam.clone();
        let (iam_key, iam_secret, webhook_secret, webhook_version) =
            self.stored_credentials(environment.environment_id).await?;
        if let (Some(secret), Some(version)) = (webhook_secret, webhook_version) {
            settings.webhook_secret = Some(secret);
            settings.webhook_key_version = version;
        }
        let client = IamClient::for_environment(
            &settings,
            &environment.iam_app_id,
            iam_secret,
            &iam_key,
            environment.iam_environment_id,
        )
        .map_err(|_| AppError::BadGateway)?;
        Ok(Arc::new(client.with_directory(pool)))
    }

    fn compose(
        &self,
        parent: &AppState,
        environment: &TestingEnvironment,
        pool: sqlx::PgPool,
        identity: Arc<IamClient>,
    ) -> AppState {
        let limits = self.settings.limits.domain_limits();
        let idempotency_ttl = self.settings.limits.idempotency_ttl;
        let audit_retention = self.settings.worker.audit_retention;
        let identity_port: Arc<dyn IdentityProvider> = Arc::clone(&identity) as _;

        parent.for_testing_environment(
            pool.clone(),
            Arc::clone(&identity_port),
            Arc::new(TodoService::new(
                pool.clone(),
                Arc::clone(&identity_port),
                limits,
                idempotency_ttl,
                audit_retention,
                self.settings.worker.todo_tombstone_retention,
            )),
            Arc::new(ProjectService::new(
                pool.clone(),
                Arc::clone(&identity_port),
                limits,
                idempotency_ttl,
                audit_retention,
            )),
            Arc::new(NotificationSettingsService::new(pool, audit_retention)),
            identity,
            crate::api::TestingContext {
                environment_id: environment.environment_id,
                max_projects: self.testing.max_projects.get(),
                max_todos: self.testing.max_todos.get(),
            },
        )
    }

    /// Reads and decrypts the IAM credentials bound to one environment.
    ///
    /// Ciphertexts are deliberately absent from [`TestingEnvironment`], which
    /// is a serializable projection: they are fetched only here, only for the
    /// environment being activated.
    async fn stored_credentials(
        &self,
        environment_id: Uuid,
    ) -> Result<
        (
            SecretString,
            SecretString,
            Option<SecretString>,
            Option<i64>,
        ),
        AppError,
    > {
        let (key, secret, webhook, version): (String, String, Option<String>, Option<i64>) =
            sqlx::query_as(
                r#"
                SELECT iam_environment_key_ciphertext,
                       iam_app_secret_ciphertext,
                       iam_webhook_secret_ciphertext,
                       iam_webhook_key_version
                FROM commit.testing_environments
                WHERE environment_id = $1
                  AND status = 'active'
                "#,
            )
            .bind(environment_id)
            .fetch_optional(self.production())
            .await?
            .ok_or(AppError::Unauthenticated)?;

        Ok((
            self.decrypt(environment_id, "iam-key", &key)?,
            self.decrypt(environment_id, "iam-app", &secret)?,
            webhook
                .as_deref()
                .map(|stored| self.decrypt(environment_id, "iam-webhook", stored))
                .transpose()?,
            version,
        ))
    }

    /// Resolves a presented root key to the environment it opens.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::Unauthenticated`] for an unknown or malformed key.
    pub async fn environment_for_key(&self, key: &SecretString) -> Result<Uuid, AppError> {
        super::validate_root_key(secrecy::ExposeSecret::expose_secret(key))?;
        let digest = super::key_digest(secrecy::ExposeSecret::expose_secret(key));
        sqlx::query_scalar(
            r#"
            SELECT environment_id
            FROM commit.testing_environments
            WHERE root_key_digest = $1
              AND status = 'active'
            "#,
        )
        .bind(digest.as_slice())
        .fetch_optional(self.production())
        .await?
        .ok_or(AppError::Unauthenticated)
    }

    async fn evict(&self, environment_id: Uuid) {
        let stale = self.runtimes.lock().await.remove(&environment_id);
        if let Some(stale) = stale {
            stale.pool.close().await;
        }
    }

    async fn testing_pool(&self) -> Result<sqlx::PgPool, AppError> {
        postgres::connect_schema(&self.testing.database, "silicon-commit-testing", "public")
            .await
            .map_err(|_| AppError::ProviderUnavailable)
    }

    /// Replays Commit's own migrations into the environment's private schema.
    ///
    /// Replaying the real migrations is what makes a testing environment an
    /// exact replica rather than an approximation: the schema, constraints,
    /// triggers, and enums are the production ones, rewritten only in their
    /// schema qualification.
    async fn provision_schema(&self, environment_id: Uuid) -> Result<(), AppError> {
        let schema = schema_name(environment_id);
        let pool = self.testing_pool().await?;
        let mut transaction = pool.begin().await?;
        Self::lock(&mut transaction, environment_id).await?;

        sqlx::raw_sql(AssertSqlSafe(
            "CREATE TABLE IF NOT EXISTS public.commit_testing_migrations (
                 schema_name text NOT NULL,
                 version bigint NOT NULL,
                 checksum bytea NOT NULL,
                 PRIMARY KEY (schema_name, version)
             )",
        ))
        .execute(&mut *transaction)
        .await?;

        // The schema itself is the truth about what has been applied. If it is
        // gone -- cleaned, purged, or dropped by hand -- any ledger rows left
        // behind describe objects that no longer exist, and keeping them would
        // make the rebuild skip every migration and leave an empty schema.
        let schema_exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1)")
                .bind(&schema)
                .fetch_one(&mut *transaction)
                .await?;
        if !schema_exists {
            sqlx::query("DELETE FROM public.commit_testing_migrations WHERE schema_name = $1")
                .bind(&schema)
                .execute(&mut *transaction)
                .await?;
        }

        for migration in MIGRATOR
            .iter()
            .filter(|migration| !CONTROL_PLANE_ONLY.contains(&migration.version))
        {
            let existing: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT checksum FROM public.commit_testing_migrations WHERE schema_name = $1 AND version = $2",
            )
            .bind(&schema)
            .bind(migration.version)
            .fetch_optional(&mut *transaction)
            .await?;
            if let Some(checksum) = existing {
                if checksum != migration.checksum.as_ref() {
                    return Err(AppError::BadGateway);
                }
                continue;
            }
            sqlx::raw_sql(AssertSqlSafe(scope_sql(migration.sql.as_ref(), &schema)))
                .execute(&mut *transaction)
                .await?;
            sqlx::query(
                "INSERT INTO public.commit_testing_migrations (schema_name, version, checksum) VALUES ($1, $2, $3)",
            )
            .bind(&schema)
            .bind(migration.version)
            .bind(migration.checksum.as_ref())
            .execute(&mut *transaction)
            .await?;
        }

        Self::pin_environment_column(&mut transaction, &schema, environment_id).await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Adds the environment-pinning column to every table in the schema.
    ///
    /// The schema is already private to one environment, so this column proves
    /// nothing about isolation on its own. Its `CHECK` makes the pin structural:
    /// a row belonging to another environment cannot be written even by a
    /// defective query or a hand-run statement.
    async fn pin_environment_column(
        transaction: &mut Transaction<'_, Postgres>,
        schema: &str,
        environment_id: Uuid,
    ) -> Result<(), AppError> {
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT tablename::text FROM pg_tables WHERE schemaname = $1")
                .bind(schema)
                .fetch_all(&mut **transaction)
                .await?;
        for table in tables {
            let quoted = table.replace('"', "\"\"");
            sqlx::raw_sql(AssertSqlSafe(format!(
                r#"ALTER TABLE {schema}."{quoted}"
                   ADD COLUMN IF NOT EXISTS testing_environment_id uuid
                   NOT NULL DEFAULT '{environment_id}'
                   CHECK (testing_environment_id = '{environment_id}')"#
            )))
            .execute(&mut **transaction)
            .await?;
        }
        Ok(())
    }

    async fn lock(
        transaction: &mut Transaction<'_, Postgres>,
        environment_id: Uuid,
    ) -> Result<(), AppError> {
        // The environment id is mixed into no lock: the lifecycle lock is
        // global on purpose. It is still taken per transaction, so it is
        // released by commit or rollback either way.
        let _ = environment_id;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(SCHEMA_LIFECYCLE_LOCK)
            .execute(&mut **transaction as &mut PgConnection)
            .await?;
        Ok(())
    }
}

/// Rewrites a production migration to build the same objects inside one
/// environment's private schemas.
///
/// Commit's migrations name exactly two schemas, `commit` and
/// `commit_private`, and name them both qualified (`commit.todos`) and bare
/// (`CREATE SCHEMA commit`, `REVOKE ALL ON SCHEMA commit`). Both forms are
/// rewritten.
///
/// String literals and comments are copied verbatim, because a comment that
/// happens to use the word "commit" as a verb is prose, not a schema
/// reference. Dollar-quoted function bodies *are* rewritten: trigger bodies
/// reference schema-qualified objects and must follow their schema.
fn scope_sql(sql: &str, schema: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 64);
    let bytes = sql.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        let rest = &sql[index..];

        // A single-quoted literal, with '' as the escape, is prose or data.
        if bytes[index] == b'\'' {
            let end = literal_end(sql, index);
            out.push_str(&sql[index..end]);
            index = end;
            continue;
        }
        // Line and block comments are copied as written.
        if rest.starts_with("--") {
            let end = sql[index..]
                .find('\n')
                .map_or(sql.len(), |offset| index + offset);
            out.push_str(&sql[index..end]);
            index = end;
            continue;
        }
        if rest.starts_with("/*") {
            let end = sql[index + 2..]
                .find("*/")
                .map_or(sql.len(), |offset| index + 2 + offset + 2);
            out.push_str(&sql[index..end]);
            index = end;
            continue;
        }
        // A dollar-quote delimiter is copied; its body keeps being scanned, so
        // qualified references inside a function body are rewritten too.
        if bytes[index] == b'$'
            && let Some(tag) = dollar_tag(rest)
        {
            out.push_str(tag);
            index += tag.len();
            continue;
        }

        if let Some(replaced) = schema_identifier(sql, index, schema) {
            out.push_str(&replaced.0);
            index = replaced.1;
            continue;
        }

        let character = rest.chars().next().unwrap_or('\0');
        out.push(character);
        index += character.len_utf8();
    }

    out
}

/// Returns the byte index just past a single-quoted literal starting at
/// `start`, treating `''` as an escaped quote.
fn literal_end(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            if bytes.get(index + 1) == Some(&b'\'') {
                index += 2;
                continue;
            }
            return index + 1;
        }
        index += 1;
    }
    sql.len()
}

/// Recognizes a `$tag$` delimiter at the start of `rest`.
fn dollar_tag(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'$' => return Some(&rest[..=index]),
            byte if byte.is_ascii_alphanumeric() || byte == b'_' => index += 1,
            _ => return None,
        }
    }
    None
}

/// Rewrites `commit` or `commit_private` when it stands alone as an
/// identifier, returning the replacement and the index just past it.
fn schema_identifier(sql: &str, index: usize, schema: &str) -> Option<(String, usize)> {
    const PRIVATE: &str = "commit_private";
    const PUBLIC: &str = "commit";

    let bytes = sql.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if index > 0 && is_word(bytes[index - 1]) {
        return None;
    }
    for (name, replacement) in [
        (PRIVATE, format!("{schema}_private")),
        (PUBLIC, schema.to_owned()),
    ] {
        if sql[index..].starts_with(name) {
            let end = index + name.len();
            if bytes.get(end).is_none_or(|byte| !is_word(*byte)) {
                return Some((replacement, end));
            }
        }
    }
    None
}

/// Input accepted by environment creation.
#[derive(Debug)]
pub struct CreateEnvironment {
    /// Owning IAM organization UUID.
    pub organization_id: Uuid,
    /// Owning public organization handle.
    pub org_id: String,
    /// Creating membership.
    pub creator_membership_id: Uuid,
    /// Creating principal's IAM UUID.
    pub creator_principal_id: Uuid,
    /// Creating actor's kind.
    pub creator_actor_type: crate::domain::ActorType,
    /// Creating actor's public handle.
    pub creator_actor_id: String,
    /// Environment name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Paired IAM testing environment.
    pub iam_environment_id: Uuid,
    /// Application ID inside that IAM environment.
    pub iam_app_id: String,
    /// The IAM environment's 32-character key.
    pub iam_environment_key: SecretString,
    /// Application secret inside that IAM environment.
    pub iam_app_secret: SecretString,
    /// Optional webhook signing secret.
    pub iam_webhook_secret: Option<SecretString>,
    /// Key version bound to the webhook secret.
    pub iam_webhook_key_version: Option<i64>,
}

/// What one retention pass did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RetentionOutcome {
    /// Environments deleted for exceeding the idle window.
    pub deleted_for_idleness: usize,
    /// Environments destroyed permanently after their recovery window.
    pub purged: usize,
}

#[cfg(test)]
mod tests {
    use super::scope_sql;

    #[test]
    fn scoping_rewrites_qualified_and_bare_schema_references() {
        let sql = "CREATE SCHEMA commit;\n\
                   CREATE SCHEMA commit_private;\n\
                   CREATE TABLE commit.todos (id uuid);\n\
                   REVOKE ALL ON SCHEMA commit FROM PUBLIC;\n\
                   REVOKE ALL ON ALL TABLES IN SCHEMA commit FROM PUBLIC;\n\
                   ALTER DEFAULT PRIVILEGES IN SCHEMA commit_private REVOKE ALL ON TABLES FROM PUBLIC;";
        let scoped = scope_sql(sql, "commit_test_abc");

        assert!(scoped.contains("CREATE SCHEMA commit_test_abc;"));
        assert!(scoped.contains("CREATE SCHEMA commit_test_abc_private;"));
        assert!(scoped.contains("CREATE TABLE commit_test_abc.todos"));
        assert!(scoped.contains("ON SCHEMA commit_test_abc FROM PUBLIC"));
        assert!(scoped.contains("IN SCHEMA commit_test_abc_private REVOKE"));
        assert!(!scoped.contains(" commit "));
        assert!(!scoped.contains("commit."));
    }

    #[test]
    fn scoping_leaves_prose_and_literals_alone() {
        let sql = "-- checked at transaction commit rather than per row\n\
                   COMMENT ON TABLE commit.todos IS 'commit is a verb here';\n\
                   /* commit block comment */\n\
                   INSERT INTO commit.todos (note) VALUES ('it''s commit, quoted');";
        let scoped = scope_sql(sql, "commit_test_abc");

        assert!(scoped.contains("-- checked at transaction commit rather than per row"));
        assert!(scoped.contains("'commit is a verb here'"));
        assert!(scoped.contains("/* commit block comment */"));
        assert!(scoped.contains("'it''s commit, quoted'"));
        assert!(scoped.contains("COMMENT ON TABLE commit_test_abc.todos"));
        assert!(scoped.contains("INSERT INTO commit_test_abc.todos"));
    }

    #[test]
    fn scoping_follows_references_inside_a_function_body() {
        let sql = "CREATE FUNCTION commit_private.guard() RETURNS trigger AS $$\n\
                   BEGIN\n\
                       PERFORM 1 FROM commit.todos WHERE id = NEW.id;\n\
                       RAISE EXCEPTION 'commit stays quoted' USING ERRCODE = '23514';\n\
                   END;\n\
                   $$ LANGUAGE plpgsql;";
        let scoped = scope_sql(sql, "commit_test_abc");

        assert!(scoped.contains("CREATE FUNCTION commit_test_abc_private.guard()"));
        assert!(scoped.contains("FROM commit_test_abc.todos"));
        assert!(scoped.contains("'commit stays quoted'"));
    }
}
