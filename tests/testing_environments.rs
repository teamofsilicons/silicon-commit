//! PostgreSQL-backed coverage for testing-environment provisioning.
//!
//! These cases exercise the DDL that builds an environment's private schema.
//! Type checking cannot see any of it, so it is proved against a real server
//! or not at all.

use std::{
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

use silicon_commit::{
    config::{DatabaseSettings, Settings, TestingSettings},
    domain::ActorType,
    infrastructure::postgres,
    testing::{TestingRegistry, storage::CreateEnvironment},
};

#[tokio::test]
async fn environment_lifecycle_provisions_isolates_and_destroys_a_replica() -> anyhow::Result<()> {
    let Some((production, registry, organization_id)) = harness().await? else {
        return Ok(());
    };

    let (environment, key) = registry
        .create_environment(environment_input(organization_id, "checkout-e2e"))
        .await
        .context("create testing environment")?;
    assert_eq!(environment.status, "active");
    assert_eq!(key.expose_secret().len(), 32);
    assert!(
        key.expose_secret()
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric())
    );

    // The schema is a real replica: Commit's own tables, built by Commit's own
    // migrations, and empty.
    let schema = format!("commit_test_{}", environment.environment_id.simple());
    let testing_pool = testing_pool().await?;
    for table in [
        "todos",
        "projects",
        "todo_notes",
        "project_tasks",
        "outbox_events",
        "silicon_notification_settings",
    ] {
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(format!("{schema}.{table}"))
            .fetch_one(&testing_pool)
            .await?;
        assert!(exists, "{schema}.{table} was not provisioned");
    }
    let todo_count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {schema}.todos"
    )))
    .fetch_one(&testing_pool)
    .await?;
    assert_eq!(todo_count, 0, "a new environment must start empty");

    // The control plane holds no test data, and the test plane holds no
    // control records.
    let control_leaked: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(format!("{schema}.testing_environments"))
        .fetch_one(&testing_pool)
        .await?;
    assert!(
        !control_leaked,
        "the control-plane registry must not be replayed into a testing schema"
    );

    // Every table is pinned to this environment, so a row belonging to another
    // one cannot be written even by hand.
    let pinned: i64 = sqlx::query_scalar(
        r"
        SELECT count(*)
        FROM information_schema.columns
        WHERE table_schema = $1
          AND column_name = 'testing_environment_id'
        ",
    )
    .bind(&schema)
    .fetch_one(&testing_pool)
    .await?;
    let tables: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname = $1")
        .bind(&schema)
        .fetch_one(&testing_pool)
        .await?;
    assert_eq!(pinned, tables, "every table must carry the environment pin");

    let foreign = Uuid::now_v7();
    let rejected = sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO {schema}.organization_projection (organization_id, org_id, testing_environment_id)
         VALUES ($1, 'intruder', $2)"
    )))
    .bind(Uuid::now_v7())
    .bind(foreign)
    .execute(&testing_pool)
    .await;
    assert!(
        rejected.is_err(),
        "a row pinned to another environment must be refused"
    );

    // The key resolves to its environment, and rotation revokes the old one.
    assert_eq!(
        registry.environment_for_key(&key).await?,
        environment.environment_id
    );
    let rotated = registry.rotate_root_key(environment.environment_id).await?;
    assert_ne!(rotated.expose_secret(), key.expose_secret());
    assert!(
        registry.environment_for_key(&key).await.is_err(),
        "a rotated-away key must stop working immediately"
    );
    assert_eq!(
        registry.environment_for_key(&rotated).await?,
        environment.environment_id
    );

    // Cleaning empties the environment but keeps it usable under the same key.
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO {schema}.organization_projection (organization_id, org_id) VALUES ($1, 'acme')"
    )))
    .bind(Uuid::now_v7())
    .execute(&testing_pool)
    .await
    .context("seed a row before cleaning")?;
    registry
        .clean_environment(environment.environment_id)
        .await
        .context("clean the environment")?;
    let after_clean: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {schema}.organization_projection"
    )))
    .fetch_one(&testing_pool)
    .await
    .context("count rows after cleaning")?;
    assert_eq!(after_clean, 0, "clean must remove every stored row");
    assert_eq!(
        registry.environment_for_key(&rotated).await?,
        environment.environment_id,
        "clean must not revoke the key"
    );

    // Deletion revokes the key immediately and starts the recovery window.
    registry
        .delete_environment(environment.environment_id)
        .await?;
    assert!(
        registry.environment_for_key(&rotated).await.is_err(),
        "deletion must revoke the key at once"
    );
    let deleted = registry
        .load(environment.environment_id, organization_id)
        .await?;
    assert_eq!(deleted.status, "deleted");
    assert!(deleted.purge_after.is_some());

    // Restoration issues a new key, because deletion destroyed the old one.
    let restored_key = registry
        .restore_environment(environment.environment_id)
        .await?;
    assert_eq!(
        registry.environment_for_key(&restored_key).await?,
        environment.environment_id
    );

    // Purging destroys the schema and the record together.
    registry
        .purge_environment(environment.environment_id)
        .await?;
    let schema_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.schemata WHERE schema_name = $1)",
    )
    .bind(&schema)
    .fetch_one(&testing_pool)
    .await?;
    assert!(!schema_exists, "purge must drop the environment schema");
    let record_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commit.testing_environments WHERE environment_id = $1)",
    )
    .bind(environment.environment_id)
    .fetch_one(&production)
    .await?;
    assert!(!record_exists, "purge must remove the control record");

    Ok(())
}

#[tokio::test]
async fn environments_are_isolated_from_each_other() -> anyhow::Result<()> {
    let Some((_production, registry, organization_id)) = harness().await? else {
        return Ok(());
    };

    let (first, _) = registry
        .create_environment(environment_input(organization_id, "first"))
        .await?;
    let (second, _) = registry
        .create_environment(environment_input(organization_id, "second"))
        .await?;

    let testing_pool = testing_pool().await?;
    let first_schema = format!("commit_test_{}", first.environment_id.simple());
    let second_schema = format!("commit_test_{}", second.environment_id.simple());
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO {first_schema}.organization_projection (organization_id, org_id) VALUES ($1, 'first-org')"
    )))
    .bind(Uuid::now_v7())
    .execute(&testing_pool)
    .await?;

    let seen_by_second: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {second_schema}.organization_projection"
    )))
    .fetch_one(&testing_pool)
    .await?;
    assert_eq!(
        seen_by_second, 0,
        "one environment's rows must be invisible to another"
    );

    // Cleaning one environment must not disturb the other.
    registry.clean_environment(second.environment_id).await?;
    let survived: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {first_schema}.organization_projection"
    )))
    .fetch_one(&testing_pool)
    .await?;
    assert_eq!(survived, 1, "cleaning one environment emptied another");

    registry.purge_environment(first.environment_id).await?;
    registry.purge_environment(second.environment_id).await?;
    Ok(())
}

#[tokio::test]
async fn idle_environments_are_deleted_and_expired_ones_purged() -> anyhow::Result<()> {
    let Some((production, registry, organization_id)) = harness().await? else {
        return Ok(());
    };

    let (idle, key) = registry
        .create_environment(environment_input(organization_id, "idle"))
        .await?;
    sqlx::query(
        "UPDATE commit.testing_environments
         SET last_activity_at = transaction_timestamp() - interval '16 days'
         WHERE environment_id = $1",
    )
    .bind(idle.environment_id)
    .execute(&production)
    .await?;

    let outcome = registry.run_retention().await?;
    assert!(outcome.deleted_for_idleness >= 1);
    assert!(
        registry.environment_for_key(&key).await.is_err(),
        "an auto-deleted environment must stop accepting its key"
    );

    // Past the recovery deadline, the next pass destroys it permanently.
    sqlx::query(
        "UPDATE commit.testing_environments
         SET purge_after = transaction_timestamp() - interval '1 day'
         WHERE environment_id = $1",
    )
    .bind(idle.environment_id)
    .execute(&production)
    .await?;
    let outcome = registry.run_retention().await?;
    assert!(outcome.purged >= 1);
    let remaining: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commit.testing_environments WHERE environment_id = $1)",
    )
    .bind(idle.environment_id)
    .fetch_one(&production)
    .await?;
    assert!(!remaining, "an expired environment must be destroyed");
    Ok(())
}

/// One creator per organization.
///
/// The same handle backed by a different principal is an identity
/// contradiction, and Commit refuses it — so a fixture that wants two
/// environments in one organization must keep the creator stable.
fn creator(organization_id: Uuid) -> (Uuid, Uuid) {
    let bytes = organization_id.as_bytes();
    let mut membership = *bytes;
    membership[0] ^= 0x11;
    let mut principal = *bytes;
    principal[0] ^= 0x22;
    (Uuid::from_bytes(membership), Uuid::from_bytes(principal))
}

fn environment_input(organization_id: Uuid, name: &str) -> CreateEnvironment {
    let (membership_id, principal_id) = creator(organization_id);
    CreateEnvironment {
        organization_id,
        // The harness seeds this exact handle; a different one is a genuine
        // identity contradiction and is refused.
        org_id: org_handle(organization_id),
        creator_membership_id: membership_id,
        creator_principal_id: principal_id,
        creator_actor_type: ActorType::Carbon,
        creator_actor_id: "ada:acme".to_owned(),
        name: name.to_owned(),
        description: Some("provisioning proof".to_owned()),
        iam_environment_id: Uuid::now_v7(),
        iam_app_id: "acme>commit".to_owned(),
        iam_environment_key: SecretString::from("A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6".to_owned()),
        iam_app_secret: SecretString::from("ask_test_secret".to_owned()),
        iam_webhook_secret: Some(SecretString::from(
            "webhook-secret-with-at-least-32-characters".to_owned(),
        )),
        iam_webhook_key_version: Some(1),
    }
}

/// Builds the production pool, the registry, and one projected organization
/// the control records can reference.
async fn harness() -> anyhow::Result<Option<(PgPool, TestingRegistry, Uuid)>> {
    let (Ok(production_url), Ok(_)) = (
        std::env::var("COMMIT_TEST_DATABASE_URL"),
        std::env::var("COMMIT_TEST_TESTING_DATABASE_URL"),
    ) else {
        eprintln!(
            "skipping testing-environment integration test: COMMIT_TEST_DATABASE_URL and COMMIT_TEST_TESTING_DATABASE_URL must both be set"
        );
        return Ok(None);
    };

    let production_settings = database_settings(&production_url)?;
    let migrator = postgres::connect_migrator(&production_settings, "commit-testing-migrator")
        .await
        .context("connect migrator")?;
    let owner = sqlx::query_scalar::<_, String>("SELECT current_user::text")
        .fetch_one(&migrator)
        .await?;
    postgres::migrate(&migrator, &owner)
        .await
        .context("apply migrations")?;
    migrator.close().await;

    let production = postgres::connect(&production_settings, "commit-testing-runtime").await?;
    let organization_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO commit.organization_projection (organization_id, org_id)
         VALUES ($1, $2)",
    )
    .bind(organization_id)
    .bind(org_handle(organization_id))
    .execute(&production)
    .await?;

    let settings = Settings::from_env_for_api().ok();
    let Some(settings) = settings else {
        bail!(
            "testing-environment tests need the API settings environment; run them through the documented recipe"
        );
    };
    let registry =
        TestingRegistry::new(production.clone(), Arc::new(settings), testing_settings()?)
            .map_err(|_| anyhow::anyhow!("testing settings are unusable"))?;

    Ok(Some((production, registry, organization_id)))
}

/// The public handle the harness projects for one organization UUID.
fn org_handle(organization_id: Uuid) -> String {
    format!("acme-{}", organization_id.simple())
}

async fn testing_pool() -> anyhow::Result<PgPool> {
    let url = std::env::var("COMMIT_TEST_TESTING_DATABASE_URL")?;
    postgres::connect_schema(&database_settings(&url)?, "commit-testing-probe", "public").await
}

fn testing_settings() -> anyhow::Result<TestingSettings> {
    let url = std::env::var("COMMIT_TEST_TESTING_DATABASE_URL")?;
    let Some(max_projects) = NonZeroUsize::new(10) else {
        bail!("project cap must be non-zero");
    };
    let Some(max_todos) = NonZeroUsize::new(100) else {
        bail!("todo cap must be non-zero");
    };
    Ok(TestingSettings {
        database: database_settings(&url)?,
        encryption_key: SecretString::from(STANDARD.encode([7_u8; 32])),
        idle_deletion_after: Duration::from_hours(15 * 24),
        purge_after: Duration::from_hours(30 * 24),
        max_projects,
        max_todos,
    })
}

fn database_settings(url: &str) -> anyhow::Result<DatabaseSettings> {
    let Some(max_connections) = NonZeroU32::new(8) else {
        bail!("pool size must be non-zero");
    };
    Ok(DatabaseSettings {
        url: SecretString::from(url.to_owned()),
        max_connections,
        min_connections: 0,
        acquire_timeout: Duration::from_secs(5),
        statement_timeout: Duration::from_secs(60),
    })
}
