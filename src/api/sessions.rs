//! Public IAM application-session bridge.
//!
//! Commit never sees a Carbon's or Silicon's IAM credentials. The caller
//! completes IAM's own login and presents the resulting short-lived token;
//! Commit exchanges it using the application secret, which stays server-side.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

use crate::{
    application::map_provider_error,
    domain::{Actor, OrganizationId, PublicOrganizationId},
    error::AppError,
};

use super::{
    AppState,
    auth::action,
    extract::{Idempotency, StrictJson},
};

/// Login accepts only the short-lived token IAM issued for Commit.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginInput {
    /// Single-use IAM short-lived token. Never a password or an IAM credential.
    pub short_lived_token: SecretString,
}

/// Continues an existing application session.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshInput {
    /// Current rotating application refresh token.
    pub refresh_token: SecretString,
}

/// Revokes a Commit application token through IAM.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogoutInput {
    /// Refresh token to end the whole family, or an access token for just itself.
    pub token: SecretString,
}

/// An issued application session.
#[derive(Debug, Serialize)]
pub struct SessionResponse {
    /// Opaque IAM access token.
    pub access_token: String,
    /// Opaque IAM refresh token.
    pub refresh_token: String,
    /// Always `Bearer`.
    pub token_type: &'static str,
    /// Seconds until the access token expires.
    pub expires_in: i64,
    /// Space-delimited granted scopes.
    pub scope: String,
    /// The authenticated actor.
    pub actor: Actor,
    /// IAM's internal organization UUID.
    pub organization_id: OrganizationId,
    /// Immutable public organization handle.
    pub org_id: PublicOrganizationId,
}

/// `POST /api/v1/auth/login`.
pub(crate) async fn login(
    State(state): State<AppState>,
    Idempotency(key): Idempotency,
    StrictJson(input): StrictJson<LoginInput>,
) -> Result<Response, AppError> {
    let sessions = state.sessions()?;
    let session = sessions
        .login(&input.short_lived_token, key.as_str())
        .await
        .map_err(map_provider_error)?;
    Ok((no_store(), Json(response(session))).into_response())
}

/// `POST /api/v1/auth/refresh`.
pub(crate) async fn refresh(
    State(state): State<AppState>,
    Idempotency(key): Idempotency,
    StrictJson(input): StrictJson<RefreshInput>,
) -> Result<Response, AppError> {
    let sessions = state.sessions()?;
    let session = sessions
        .refresh(&input.refresh_token, key.as_str())
        .await
        .map_err(map_provider_error)?;
    Ok((no_store(), Json(response(session))).into_response())
}

/// `POST /api/v1/auth/logout`.
pub(crate) async fn logout(
    State(state): State<AppState>,
    Idempotency(key): Idempotency,
    StrictJson(input): StrictJson<LogoutInput>,
) -> Result<Response, AppError> {
    let sessions = state.sessions()?;
    sessions
        .logout(&input.token, key.as_str())
        .await
        .map_err(map_provider_error)?;
    Ok((StatusCode::NO_CONTENT, no_store()).into_response())
}

/// `GET /api/v1/auth/me`.
pub(crate) async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let actor = state.authenticate(&headers, action::AUTH_ME, None).await?;
    Ok((
        no_store(),
        Json(serde_json::json!({
            "actor": actor.actor,
            "organization_id": actor.organization_id,
            "org_id": actor.org_id,
            "membership_id": actor.membership_id,
            "org_role": organization_role(&actor),
            "capabilities": actor.capabilities.names().collect::<Vec<_>>(),
        })),
    )
        .into_response())
}

fn response(session: crate::infrastructure::clients::iam::IamSession) -> SessionResponse {
    SessionResponse {
        access_token: session.access_token.expose_secret().to_owned(),
        refresh_token: session.refresh_token.expose_secret().to_owned(),
        token_type: "Bearer",
        expires_in: session.expires_in,
        scope: session.scope,
        actor: session.actor,
        organization_id: session.organization_id,
        org_id: session.org_id,
    }
}

const fn organization_role(actor: &crate::application::ports::VerifiedActor) -> &'static str {
    use crate::application::ports::OrganizationRole;

    match actor.organization_role {
        OrganizationRole::Owner => "owner",
        OrganizationRole::Admin => "admin",
        OrganizationRole::Member => "member",
    }
}

/// Session material must never be cached by an intermediary.
fn no_store() -> [(header::HeaderName, header::HeaderValue); 1] {
    [(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    )]
}
