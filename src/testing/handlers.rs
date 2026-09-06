//! Testing-environment HTTP handlers.
//!
//! These run in the production plane: an environment is created, listed,
//! rotated, cleaned, deleted, and restored by an ordinary authenticated
//! organization member, not by a test key. Only *using* an environment
//! requires the root key.

use axum::{Json, extract::State, http::HeaderMap, http::StatusCode, response::Response};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    api::{AppState, auth::action, extract::StrictPath},
    application::ports::{OrganizationRole, VerifiedActor},
    error::AppError,
};

use super::{TestingEnvironment, TestingRegistry, storage::CreateEnvironment};

/// Request body for creating a testing environment.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateInput {
    /// Human-readable environment name.
    pub name: String,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
    /// The IAM testing environment this Commit environment is paired with.
    pub iam_environment_id: Uuid,
    /// The Commit application ID inside that IAM testing environment.
    pub iam_app_id: String,
    /// The IAM testing environment's 32-character key.
    pub iam_environment_key: SecretString,
    /// The application secret issued inside that IAM testing environment.
    pub iam_app_secret: SecretString,
    /// Optional webhook signing secret for the environment's IAM deliveries.
    #[serde(default)]
    pub iam_webhook_secret: Option<SecretString>,
    /// Key version bound to `iam_webhook_secret`.
    #[serde(default)]
    pub iam_webhook_key_version: Option<i64>,
}

/// An environment plus a freshly minted key. The key is shown exactly once per
/// operation that mints it, and is otherwise retrievable only by an authorized
/// caller through the key endpoint.
#[derive(Debug, Serialize)]
pub struct EnvironmentWithKey {
    /// The environment.
    #[serde(flatten)]
    pub environment: TestingEnvironment,
    /// The 32-character root key.
    pub key: String,
}

/// Just a key.
#[derive(Debug, Serialize)]
pub struct KeyResponse {
    /// The 32-character root key.
    pub key: String,
}

/// `POST /api/v1/testing/environments`.
pub(crate) async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    crate::api::extract::StrictJson(input): crate::api::extract::StrictJson<CreateInput>,
) -> Result<Response, AppError> {
    let actor = state
        .authenticate(&headers, action::TESTING_ENVIRONMENTS_CREATE, None)
        .await?;
    let registry = state.testing_registry()?;
    validate_name(&input.name)?;
    validate_description(input.description.as_deref())?;
    if input.iam_environment_id.is_nil() {
        return Err(AppError::BadRequest {
            code: "iam_environment_required".into(),
        });
    }
    if input.iam_webhook_secret.is_some() != input.iam_webhook_key_version.is_some() {
        return Err(AppError::BadRequest {
            code: "iam_webhook_secret_and_version_required_together".into(),
        });
    }

    let (environment, key) = registry
        .create_environment(CreateEnvironment {
            organization_id: actor.organization_id.into_uuid(),
            org_id: actor.org_id.as_str().to_owned(),
            creator_membership_id: actor.membership_id,
            creator_principal_id: actor.actor.principal_id.into_uuid(),
            creator_actor_type: actor.actor.actor_type,
            creator_actor_id: actor.actor.id.as_str().to_owned(),
            name: input.name,
            description: input.description,
            iam_environment_id: input.iam_environment_id,
            iam_app_id: input.iam_app_id,
            iam_environment_key: input.iam_environment_key,
            iam_app_secret: input.iam_app_secret,
            iam_webhook_secret: input.iam_webhook_secret,
            iam_webhook_key_version: input.iam_webhook_key_version,
        })
        .await?;

    Ok(no_store_json(
        StatusCode::CREATED,
        &EnvironmentWithKey {
            environment,
            key: key.expose_secret().to_owned(),
        },
    ))
}

/// `GET /api/v1/testing/environments`.
pub(crate) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<TestingEnvironment>>, AppError> {
    let actor = state
        .authenticate(&headers, action::TESTING_ENVIRONMENTS_LIST, None)
        .await?;
    let registry = state.testing_registry()?;
    registry
        .list_environments(actor.organization_id.into_uuid(), true)
        .await
        .map(Json)
}

/// `GET /api/v1/testing/environments/{environment_id}`.
pub(crate) async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<Json<TestingEnvironment>, AppError> {
    let actor = state
        .authenticate(
            &headers,
            action::TESTING_ENVIRONMENTS_READ,
            Some(environment_id.to_string()),
        )
        .await?;
    let registry = state.testing_registry()?;
    registry
        .load(environment_id, actor.organization_id.into_uuid())
        .await
        .map(Json)
}

/// `GET /api/v1/testing/environments/{environment_id}/key`.
pub(crate) async fn key(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<Response, AppError> {
    let (registry, environment) = authorize_administration(
        &state,
        &headers,
        environment_id,
        action::TESTING_ENVIRONMENTS_KEY_READ,
    )
    .await?;
    let key = registry
        .disclose_root_key(environment.environment_id)
        .await?;
    Ok(no_store_json(
        StatusCode::OK,
        &KeyResponse {
            key: key.expose_secret().to_owned(),
        },
    ))
}

/// `POST /api/v1/testing/environments/{environment_id}/key/rotate`.
pub(crate) async fn rotate_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<Response, AppError> {
    let (registry, environment) = authorize_administration(
        &state,
        &headers,
        environment_id,
        action::TESTING_ENVIRONMENTS_KEY_ROTATE,
    )
    .await?;
    let key = registry.rotate_root_key(environment.environment_id).await?;
    Ok(no_store_json(
        StatusCode::OK,
        &KeyResponse {
            key: key.expose_secret().to_owned(),
        },
    ))
}

/// `POST /api/v1/testing/environments/{environment_id}/clean`.
///
/// Cleaning is a key-holder's operation: it needs no organization membership,
/// only the environment's root key, presented the same way it is for any other
/// test-plane request.
pub(crate) async fn clean(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let registry = state.testing_registry()?;
    let key = crate::api::testing_key(&headers)?.ok_or(AppError::Unauthenticated)?;
    let holder = registry.environment_for_key(&key).await?;
    if holder != environment_id {
        return Err(AppError::Forbidden);
    }
    registry.clean_environment(environment_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/testing/environments/{environment_id}`.
pub(crate) async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let (registry, environment) = authorize_administration(
        &state,
        &headers,
        environment_id,
        action::TESTING_ENVIRONMENTS_DELETE,
    )
    .await?;
    registry
        .delete_environment(environment.environment_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/testing/environments/{environment_id}/restore`.
pub(crate) async fn restore(
    State(state): State<AppState>,
    headers: HeaderMap,
    StrictPath(environment_id): StrictPath<Uuid>,
) -> Result<Response, AppError> {
    let (registry, environment) = authorize_administration(
        &state,
        &headers,
        environment_id,
        action::TESTING_ENVIRONMENTS_RESTORE,
    )
    .await?;
    let key = registry
        .restore_environment(environment.environment_id)
        .await?;
    Ok(no_store_json(
        StatusCode::OK,
        &KeyResponse {
            key: key.expose_secret().to_owned(),
        },
    ))
}

/// Creator, organization admin, and organization owner administer an
/// environment; every other member may only see that it exists.
async fn authorize_administration<'state>(
    state: &'state AppState,
    headers: &HeaderMap,
    environment_id: Uuid,
    action: &'static str,
) -> Result<(&'state TestingRegistry, TestingEnvironment), AppError> {
    let actor = state
        .authenticate(headers, action, Some(environment_id.to_string()))
        .await?;
    let registry = state.testing_registry()?;
    let environment = registry
        .load(environment_id, actor.organization_id.into_uuid())
        .await?;
    if administers(&actor, &environment) {
        Ok((registry, environment))
    } else {
        Err(AppError::Forbidden)
    }
}

fn administers(actor: &VerifiedActor, environment: &TestingEnvironment) -> bool {
    let is_creator = environment.creator_actor_id == actor.actor.id.as_str()
        && environment.creator_actor_type == actor.actor.actor_type;
    is_creator
        || matches!(
            actor.organization_role,
            OrganizationRole::Owner | OrganizationRole::Admin
        )
}

fn validate_name(name: &str) -> Result<(), AppError> {
    if name.trim() == name && (1..=128).contains(&name.chars().count()) {
        Ok(())
    } else {
        Err(AppError::BadRequest {
            code: "invalid_environment_name".into(),
        })
    }
}

fn validate_description(description: Option<&str>) -> Result<(), AppError> {
    match description {
        Some(description) if description.chars().count() > 4_096 => Err(AppError::BadRequest {
            code: "invalid_environment_description".into(),
        }),
        _ => Ok(()),
    }
}

/// Keys and environment records must never be cached by an intermediary.
fn no_store_json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    use axum::response::IntoResponse as _;

    (
        status,
        [(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        )],
        Json(serde_json::to_value(body).unwrap_or(serde_json::Value::Null)),
    )
        .into_response()
}
