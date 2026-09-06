//! Silicon IAM integration through the official `silicon-iam-client` crate.
//!
//! Commit is an IAM *Application*: it never collects a Carbon's or Silicon's
//! credentials. A caller presents an IAM access token, and Commit introspects
//! it against the organization the request names.
//!
//! # Why Commit keeps its own membership directory
//!
//! Measured against IAM 1.2.1, an application access token is refused
//! (`403`) by every directory read — `directory/self`, `directory/members`,
//! and `organizations/{org}/silicons/{id}` — even when the application's
//! approved scopes include `memberships.read`. The introspection snapshot is
//! complete for *the actor itself*, and nothing else.
//!
//! Commit therefore cannot ask IAM whether an assignee exists. It maintains a
//! local membership directory instead, written from the two authenticated
//! sources it does have: introspection of each acting principal, and signed
//! IAM webhook events. Assignment resolves against that directory and fails
//! closed for a member Commit has never observed. No fallback infers a member
//! from an organization role or a handle suffix.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use async_trait::async_trait;
use secrecy::{ExposeSecret as _, SecretString};
use silicon_iam_client::{
    Client, Credential, EnvironmentKey, IdempotencyKey, Mutation, WebhookSecret,
    WebhookSecretKeyring, WebhookVerifier, models,
};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    application::ports::{
        ActiveMember, AuthenticationRequest, CapabilitySet, IdentityProvider, InboundCredential,
        OrganizationRole, ProviderError, TrustedIdentity, VerifiedActor,
    },
    config::IamSettings,
    domain::{
        actor::{Actor, ActorType},
        ids::{ActorId, OrganizationId, PrincipalId, PublicOrganizationId},
    },
};

use super::ClientBuildError;

/// A verified IAM session returned by the login and refresh exchanges.
#[derive(Clone)]
pub struct IamSession {
    /// Opaque IAM access token.
    pub access_token: SecretString,
    /// Opaque IAM refresh token.
    pub refresh_token: SecretString,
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

/// One authenticated observation of an IAM membership.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MembershipObservation {
    /// IAM's internal organization UUID.
    pub organization_id: OrganizationId,
    /// Immutable public organization handle.
    pub org_id: PublicOrganizationId,
    /// IAM's internal membership UUID.
    pub membership_id: Uuid,
    /// The observed principal.
    pub actor: Actor,
    /// Whether the membership is currently active.
    pub active: bool,
    /// Current organization role, when IAM reported one.
    pub organization_role: Option<OrganizationRole>,
    /// IAM aggregate version of this observation.
    pub membership_version: i64,
    /// IAM authorization epoch of this observation.
    pub authorization_epoch: i64,
}

/// Official SDK client bound permanently to one application and one IAM plane.
#[derive(Clone)]
pub struct IamClient {
    client: Client,
    app_id: String,
    environment_id: Option<Uuid>,
    verifier: Arc<WebhookVerifier>,
    directory: Option<PgPool>,
}

impl IamClient {
    /// Builds a production IAM adapter from validated settings.
    ///
    /// # Errors
    ///
    /// Returns a redacted construction error when the IAM URL, application
    /// credential, or webhook signer configuration is unusable.
    pub fn new(settings: &IamSettings) -> Result<Self, ClientBuildError> {
        let app_id = settings
            .app_id
            .clone()
            .ok_or(ClientBuildError::InvalidCredential)?;
        let secret = settings
            .app_secret
            .clone()
            .ok_or(ClientBuildError::InvalidCredential)?;
        Self::build(settings, &app_id, secret, None)
    }

    /// Builds an adapter confined to one IAM testing environment.
    ///
    /// Every request the SDK makes, version negotiation included, carries the
    /// environment key, so a production credential can never be reached from
    /// here and a test credential can never escape into production.
    ///
    /// # Errors
    ///
    /// Returns a redacted construction error for an invalid environment key,
    /// a nil environment UUID, or unusable application credentials.
    pub fn for_environment(
        settings: &IamSettings,
        app_id: &str,
        app_secret: SecretString,
        iam_key: &SecretString,
        iam_environment_id: Uuid,
    ) -> Result<Self, ClientBuildError> {
        if iam_environment_id.is_nil() {
            return Err(ClientBuildError::InvalidCredential);
        }
        let key = EnvironmentKey::new(iam_key.expose_secret().to_owned())
            .map_err(|_| ClientBuildError::InvalidCredential)?;
        Self::build(
            settings,
            app_id,
            app_secret,
            Some((key, iam_environment_id)),
        )
    }

    fn build(
        settings: &IamSettings,
        app_id: &str,
        secret: SecretString,
        environment: Option<(EnvironmentKey, Uuid)>,
    ) -> Result<Self, ClientBuildError> {
        let mut builder = Client::builder(settings.base_url.as_str())
            .map_err(|_| ClientBuildError::InvalidEndpoint)?
            .credential(Credential::Application {
                app_id: app_id.to_owned(),
                secret,
            })
            .user_agent(concat!("silicon-commit/", env!("CARGO_PKG_VERSION")));
        let environment_id = environment.as_ref().map(|(_, id)| *id);
        if let Some((key, _)) = environment {
            builder = builder.environment(key);
        }
        let webhook_secret = settings
            .webhook_secret
            .as_ref()
            .ok_or(ClientBuildError::InvalidCredential)?;
        let keyring = WebhookSecretKeyring::new(
            settings.webhook_key_version,
            WebhookSecret::new(webhook_secret.expose_secret().to_owned())
                .map_err(|_| ClientBuildError::InvalidCredential)?,
        )
        .map_err(|_| ClientBuildError::InvalidCredential)?;

        Ok(Self {
            client: builder.build().map_err(|_| ClientBuildError::HttpClient)?,
            app_id: app_id.to_owned(),
            environment_id,
            verifier: Arc::new(WebhookVerifier::new(keyring)),
            directory: None,
        })
    }

    /// Attaches the database that stores Commit's membership directory.
    #[must_use]
    pub fn with_directory(mut self, pool: PgPool) -> Self {
        self.directory = Some(pool);
        self
    }

    /// Returns the IAM testing environment this adapter is confined to.
    #[must_use]
    pub const fn environment_id(&self) -> Option<Uuid> {
        self.environment_id
    }

    /// Proves the configured key names the expected live IAM environment.
    ///
    /// # Errors
    ///
    /// Returns an error when the key resolves to a different environment or
    /// IAM cannot be reached.
    pub async fn validate_environment(&self) -> Result<(), ProviderError> {
        let expected = self.environment_id.ok_or(ProviderError::Forbidden)?;
        let environment = self
            .client
            .environments()
            .current()
            .await
            .map_err(map_error)?;
        if environment.id != expected {
            return Err(ProviderError::Forbidden);
        }
        Ok(())
    }

    /// Exchanges an IAM short-lived token for an application session.
    ///
    /// # Errors
    ///
    /// Returns an error when IAM rejects the token or the response fails
    /// Commit's own consistency checks.
    pub async fn login(
        &self,
        short_lived_token: &SecretString,
        idempotency_key: &str,
    ) -> Result<IamSession, ProviderError> {
        validate_opaque_token(short_lived_token.expose_secret())?;
        let response = self
            .client
            .oauth()
            .login(
                &self.app_id,
                short_lived_token.expose_secret(),
                &mutation("login", idempotency_key)?,
            )
            .await
            .map_err(map_error)?;
        self.validated_session(response).await
    }

    /// Exchanges a refresh token for a new application session.
    ///
    /// # Errors
    ///
    /// Returns an error when IAM rejects the refresh token.
    pub async fn refresh(
        &self,
        refresh_token: &SecretString,
        idempotency_key: &str,
    ) -> Result<IamSession, ProviderError> {
        validate_token(refresh_token.expose_secret(), "ort_")?;
        let response = self
            .client
            .oauth()
            .refresh(
                &self.app_id,
                refresh_token.expose_secret(),
                &mutation("refresh", idempotency_key)?,
            )
            .await
            .map_err(map_error)?;
        self.validated_session(response).await
    }

    /// Revokes an access or refresh token at IAM.
    ///
    /// # Errors
    ///
    /// Returns an error when IAM rejects the revocation.
    pub async fn logout(
        &self,
        token: &SecretString,
        idempotency_key: &str,
    ) -> Result<(), ProviderError> {
        let hint = if token.expose_secret().starts_with("ort_") {
            validate_token(token.expose_secret(), "ort_")?;
            models::OAuthRevocationRequestTokenTypeHint::RefreshToken
        } else {
            validate_token(token.expose_secret(), "oat_")?;
            models::OAuthRevocationRequestTokenTypeHint::AccessToken
        };
        self.client
            .oauth()
            .revoke(
                &models::OAuthRevocationRequest {
                    token: token.expose_secret().to_owned(),
                    token_type_hint: Some(hint),
                },
                &mutation("logout", idempotency_key)?,
            )
            .await
            .map_err(map_error)
    }

    /// Verifies a signed IAM webhook delivery over its exact raw bytes.
    ///
    /// A delivery wrapped for a testing environment is accepted only by an
    /// adapter confined to that same environment, and its key never leaves
    /// this function.
    ///
    /// # Errors
    ///
    /// Returns an error when the signature, or the testing envelope, does not
    /// match this adapter's plane.
    pub fn verify_webhook(
        &self,
        headers: &http::HeaderMap,
        body: &[u8],
    ) -> Result<models::WebhookEvent, ProviderError> {
        let delivery = self
            .verifier
            .verify(headers, body)
            .map_err(|_| ProviderError::Unauthenticated)?;
        match self.client.environment() {
            Some(key) => delivery
                .verify_testing_environment(key)
                .map_err(|_| ProviderError::Unauthenticated)?,
            // Authentic, but addressed to a testing plane this adapter does
            // not serve. Routing, not authentication, is what failed.
            None if delivery.is_testing() => return Err(ProviderError::Forbidden),
            None => {}
        }
        Ok(delivery.event().clone())
    }

    async fn validated_session(
        &self,
        response: models::OAuthTokenResponse,
    ) -> Result<IamSession, ProviderError> {
        validate_token(&response.access_token, "oat_")?;
        validate_token(&response.refresh_token, "ort_")?;
        if response.token_type.as_str() != Some("Bearer") || response.expires_in <= 0 {
            return Err(ProviderError::InvalidResponse);
        }
        let org_id: PublicOrganizationId = response
            .org_id
            .as_deref()
            .ok_or(ProviderError::InvalidResponse)?
            .parse()
            .map_err(|_| ProviderError::InvalidResponse)?;
        let access_token = SecretString::from(response.access_token.clone());
        let verified = self.introspect(&access_token, &org_id).await?;

        // The token response and the introspection snapshot must describe the
        // same principal, or the session is not the one IAM just issued.
        let response_type = match response.actor.type_field {
            models::ActorRefType::Carbon => ActorType::Carbon,
            models::ActorRefType::Silicon => ActorType::Silicon,
            _ => return Err(ProviderError::Unauthenticated),
        };
        if response.actor.principal_id != verified.actor.principal_id.into_uuid()
            || response_type != verified.actor.actor_type
            || response.actor.public_id != verified.actor.id.as_str()
        {
            return Err(ProviderError::Unauthenticated);
        }

        Ok(IamSession {
            access_token,
            refresh_token: SecretString::from(response.refresh_token),
            expires_in: response.expires_in,
            scope: response.scope,
            actor: verified.actor.clone(),
            organization_id: verified.organization_id,
            org_id: verified.org_id.clone(),
        })
    }

    async fn introspect(
        &self,
        token: &SecretString,
        org_id: &PublicOrganizationId,
    ) -> Result<VerifiedActor, ProviderError> {
        validate_token(token.expose_secret(), "oat_")?;
        let mut inspected = self
            .client
            .oauth()
            .introspect(
                &models::TokenIntrospectionRequest {
                    token: token.expose_secret().to_owned(),
                    token_type_hint: Some(
                        models::TokenIntrospectionRequestTokenTypeHint::AccessToken,
                    ),
                },
                Some(org_id.as_str()),
            )
            .await
            .map_err(map_error)?;
        if !inspected.active {
            return Err(ProviderError::Unauthenticated);
        }
        let snapshot = inspected
            .authorization
            .take()
            .ok_or(ProviderError::InvalidResponse)?;
        let observation = self.observation(&inspected, &snapshot, org_id)?;

        let capabilities = CapabilitySet::try_from_names(snapshot.scopes.iter().cloned())
            .map_err(|_| ProviderError::InvalidResponse)?;
        let organization_role = observation
            .organization_role
            .ok_or(ProviderError::InvalidResponse)?;
        self.record(&observation).await?;

        Ok(VerifiedActor::new(
            observation.organization_id,
            observation.org_id.clone(),
            observation.membership_id,
            observation.actor.clone(),
            organization_role,
            capabilities,
            InboundCredential::Bearer(token.clone()),
        ))
    }

    /// Cross-checks the two halves of an introspection response against each
    /// other and against the plane this adapter serves.
    fn observation(
        &self,
        inspected: &models::TokenIntrospection,
        snapshot: &models::ApplicationAuthorization,
        org_id: &PublicOrganizationId,
    ) -> Result<MembershipObservation, ProviderError> {
        let actor_type = match snapshot.actor_type {
            models::ApplicationAuthorizationActorType::Carbon => ActorType::Carbon,
            models::ApplicationAuthorizationActorType::Silicon => ActorType::Silicon,
            models::ApplicationAuthorizationActorType::Other(_) => {
                return Err(ProviderError::Unauthenticated);
            }
        };
        let expected_type = match actor_type {
            ActorType::Carbon => models::TokenIntrospectionActorType::Carbon,
            ActorType::Silicon => models::TokenIntrospectionActorType::Silicon,
        };
        let snapshot_scopes: BTreeSet<&str> = snapshot.scopes.iter().map(String::as_str).collect();
        let introspected_scopes: BTreeSet<&str> = inspected
            .scope
            .as_deref()
            .unwrap_or_default()
            .split_ascii_whitespace()
            .collect();

        if inspected.audience.as_deref() != Some(self.app_id.as_str())
            || inspected.client_id.as_deref() != Some(self.app_id.as_str())
            || inspected.org_id.as_deref() != Some(org_id.as_str())
            || inspected.principal_id != Some(snapshot.principal_id)
            || inspected.actor_type != Some(expected_type)
            || inspected.membership_id != Some(snapshot.membership_id)
            || inspected.authorization_epoch != Some(snapshot.authorization_epoch)
            || inspected
                .expires_at
                .is_none_or(|expires| expires <= OffsetDateTime::now_utc().unix_timestamp())
            || snapshot.org_id.as_str() != org_id.as_str()
            || snapshot.audience.as_str() != self.app_id.as_str()
            || snapshot.testing_environment_id != self.environment_id
            || snapshot.principal_id.is_nil()
            || snapshot.membership_id.is_nil()
            || snapshot.organization_id.is_nil()
            || snapshot.membership_version < 1
            || snapshot.authorization_epoch < 0
            || snapshot_scopes != introspected_scopes
        {
            return Err(ProviderError::Unauthenticated);
        }

        let actor_id: ActorId = snapshot
            .public_id
            .parse()
            .map_err(|_| ProviderError::InvalidResponse)?;
        Ok(MembershipObservation {
            organization_id: OrganizationId::from_uuid(snapshot.organization_id),
            org_id: org_id.clone(),
            membership_id: snapshot.membership_id,
            actor: Actor::new(
                PrincipalId::from_uuid(snapshot.principal_id),
                actor_type,
                actor_id,
            ),
            active: true,
            organization_role: snapshot.org_role.as_deref().map(parse_role).transpose()?,
            membership_version: snapshot.membership_version,
            authorization_epoch: snapshot.authorization_epoch,
        })
    }

    async fn record(&self, observation: &MembershipObservation) -> Result<(), ProviderError> {
        let pool = self.directory.as_ref().ok_or(ProviderError::Unavailable)?;
        crate::infrastructure::postgres::record_membership_observation(pool, observation)
            .await
            .map_err(|_| ProviderError::Unavailable)
    }
}

#[async_trait]
impl IdentityProvider for IamClient {
    async fn authenticate(
        &self,
        request: &AuthenticationRequest,
    ) -> Result<VerifiedActor, ProviderError> {
        let InboundCredential::Bearer(token) = &request.credential else {
            return Err(ProviderError::Unauthenticated);
        };
        self.introspect(token, &request.org_id).await
    }

    async fn resolve_active_members(
        &self,
        org_id: &PublicOrganizationId,
        actor_ids: &[ActorId],
        required_type: Option<ActorType>,
    ) -> Result<Vec<ActiveMember>, ProviderError> {
        if actor_ids.is_empty() {
            return Ok(Vec::new());
        }
        let pool = self.directory.as_ref().ok_or(ProviderError::Unavailable)?;
        crate::infrastructure::postgres::resolve_projected_members(
            pool,
            org_id,
            actor_ids,
            required_type,
        )
        .await
    }
}

/// Explicit non-production identity provider driven by trusted headers.
#[derive(Clone, Debug, Default)]
pub struct TrustedHeaderIdentityProvider {
    directory: Vec<ActiveMember>,
}

impl TrustedHeaderIdentityProvider {
    /// Creates a trusted provider with a fixed test/development member directory.
    #[must_use]
    pub fn new(directory: Vec<ActiveMember>) -> Self {
        Self { directory }
    }
}

#[async_trait]
impl IdentityProvider for TrustedHeaderIdentityProvider {
    async fn authenticate(
        &self,
        request: &AuthenticationRequest,
    ) -> Result<VerifiedActor, ProviderError> {
        let InboundCredential::Trusted(TrustedIdentity {
            organization_id,
            org_id,
            membership_id,
            actor,
            organization_role,
            capabilities,
        }) = &request.credential
        else {
            return Err(ProviderError::Unauthenticated);
        };
        if org_id != &request.org_id {
            return Err(ProviderError::Unauthenticated);
        }
        Ok(VerifiedActor::new(
            *organization_id,
            org_id.clone(),
            *membership_id,
            actor.clone(),
            *organization_role,
            capabilities.clone(),
            request.credential.clone(),
        ))
    }

    async fn resolve_active_members(
        &self,
        org_id: &PublicOrganizationId,
        actor_ids: &[ActorId],
        required_type: Option<ActorType>,
    ) -> Result<Vec<ActiveMember>, ProviderError> {
        let mut requested_order = Vec::with_capacity(actor_ids.len());
        let mut requested_ids = HashSet::with_capacity(actor_ids.len());
        for actor_id in actor_ids {
            if requested_ids.insert(actor_id.clone()) {
                requested_order.push(actor_id.clone());
            }
        }
        if requested_order.is_empty() {
            return Ok(Vec::new());
        }

        let mut matched = HashMap::with_capacity(requested_order.len());
        for member in &self.directory {
            if &member.org_id == org_id
                && requested_ids.contains(&member.actor.id)
                && required_type.is_none_or(|kind| member.actor.actor_type == kind)
                && matched
                    .insert(member.actor.id.clone(), member.clone())
                    .is_some()
            {
                return Err(ProviderError::InvalidResponse);
            }
        }
        if matched.len() != requested_order.len() {
            return Err(ProviderError::NotFound);
        }
        requested_order
            .into_iter()
            .map(|actor_id| {
                matched
                    .remove(&actor_id)
                    .ok_or(ProviderError::InvalidResponse)
            })
            .collect()
    }
}

fn parse_role(value: &str) -> Result<OrganizationRole, ProviderError> {
    match value {
        "owner" => Ok(OrganizationRole::Owner),
        "admin" => Ok(OrganizationRole::Admin),
        "member" => Ok(OrganizationRole::Member),
        _ => Err(ProviderError::InvalidResponse),
    }
}

/// Derives IAM's required idempotency key from Commit's own operation key
/// without ever putting a caller token or its digest on the wire.
fn mutation(operation: &str, key: &str) -> Result<Mutation, ProviderError> {
    use sha2::{Digest as _, Sha256};

    let digest = Sha256::digest(format!("commit-auth:{operation}:{key}").as_bytes());
    let key =
        IdempotencyKey::parse(&hex::encode(digest)).map_err(|_| ProviderError::InvalidResponse)?;
    Ok(Mutation::with_key(key))
}

fn validate_token(value: &str, prefix: &str) -> Result<(), ProviderError> {
    if !value.starts_with(prefix)
        || value.len() <= prefix.len()
        || value.len() > 8_192
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ProviderError::Unauthenticated);
    }
    Ok(())
}

/// A short-lived token's wire form belongs to IAM, so only its shape is checked.
fn validate_opaque_token(value: &str) -> Result<(), ProviderError> {
    if value.is_empty() || value.len() > 8_192 || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(ProviderError::Unauthenticated);
    }
    Ok(())
}

#[allow(clippy::needless_pass_by_value)] // Adapter consumes map_err's owned SDK error.
fn map_error(error: silicon_iam_client::Error) -> ProviderError {
    match error.api().map(|error| error.status) {
        Some(400 | 401 | 410) => ProviderError::Unauthenticated,
        Some(403) => ProviderError::Forbidden,
        Some(404) => ProviderError::NotFound,
        Some(409) => ProviderError::Conflict,
        Some(422) => ProviderError::InvalidResponse,
        Some(429) => ProviderError::RateLimited { retry_after: None },
        _ => {
            // SDK failures may carry provider text; never log it or a token.
            tracing::warn!(dependency = "iam", "IAM request could not be verified");
            ProviderError::Unavailable
        }
    }
}
