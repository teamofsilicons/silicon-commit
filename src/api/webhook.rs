//! Signed IAM event receipt at `POST /webhook/`.
//!
//! IAM notifies Commit when a membership changes: a Carbon or Silicon is
//! removed from the organization, a role changes, a session is revoked. Commit
//! verifies the signature over the exact raw bytes, deduplicates on the IAM
//! event UUID, orders on the aggregate version, and projects the result into
//! its local membership directory.
//!
//! An event's testing key, when present, selects the plane and is never logged
//! or persisted.

use axum::{body::Bytes, extract::State, http::HeaderMap, http::StatusCode};
use silicon_iam_client::models::WebhookEvent;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{application::map_provider_error, error::AppError};

use super::AppState;

/// Maximum accepted delivery size, matching the SDK's own bound.
const MAX_WEBHOOK_BODY_BYTES: usize = 1_048_576;

/// `POST /webhook/`.
pub(crate) async fn receive(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, AppError> {
    if body.len() > MAX_WEBHOOK_BODY_BYTES {
        return Err(AppError::Unauthenticated);
    }
    let iam = state.iam()?;
    let event = iam
        .verify_webhook(&headers, &body)
        .map_err(map_provider_error)?;
    accept(&state, &event).await
}

async fn accept(state: &AppState, event: &WebhookEvent) -> Result<StatusCode, AppError> {
    let aggregate = Aggregate::parse(event);
    let applied = state.apply_iam_event(event, aggregate.as_ref()).await?;
    if !applied {
        tracing::debug!(
            event_type = %event.event_type,
            "IAM event carried nothing Commit projects"
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The `aggregate` object IAM stamps on every event.
#[derive(Debug)]
pub struct Aggregate {
    /// IAM aggregate type, such as `membership`.
    pub aggregate_type: String,
    /// IAM aggregate identifier.
    pub id: String,
    /// Monotonic aggregate version used to order deliveries.
    pub version: i64,
}

impl Aggregate {
    fn parse(event: &WebhookEvent) -> Option<Self> {
        let aggregate = event.aggregate.as_object()?;
        Some(Self {
            aggregate_type: aggregate.get("type")?.as_str()?.to_owned(),
            id: aggregate.get("id")?.as_str()?.to_owned(),
            version: aggregate.get("version")?.as_i64()?,
        })
    }
}

/// The subset of an IAM event Commit projects: one membership's current state.
#[derive(Debug)]
pub struct MembershipChange {
    /// IAM's internal organization UUID.
    pub organization_id: Uuid,
    /// Immutable public organization handle.
    pub org_id: String,
    /// IAM's internal membership UUID.
    pub membership_id: Uuid,
    /// IAM's internal principal UUID.
    pub principal_id: Uuid,
    /// `carbon` or `silicon`.
    pub actor_type: String,
    /// Stable public actor handle.
    pub actor_id: String,
    /// Whether the membership remains active after this event.
    pub active: bool,
    /// Organization role, when the event disclosed one.
    pub organization_role: Option<String>,
    /// IAM membership aggregate version.
    pub version: i64,
    /// IAM authorization epoch.
    pub authorization_epoch: i64,
    /// When IAM recorded the change.
    pub occurred_at: OffsetDateTime,
}

impl MembershipChange {
    /// Extracts every membership carried by a member-shaped IAM event.
    ///
    /// IAM publishes member state as `data.current.members[]`. Anything else —
    /// a Carbon profile update, a tag change — projects nothing, which is
    /// recorded as an authentic but unapplied receipt.
    #[must_use]
    pub fn extract(event: &WebhookEvent, organization_id: Uuid) -> Vec<Self> {
        let Some(members) = event
            .data
            .as_object()
            .and_then(|data| data.get("current"))
            .and_then(|current| current.get("members"))
            .and_then(|members| members.as_array())
        else {
            return Vec::new();
        };

        // `removed` is decided by the event name, not by a field: a
        // membership.removed event's payload still describes the member it
        // just removed.
        let removed = event
            .event_type
            .starts_with("organization.membership.removed")
            || event.event_type.starts_with("organization.member.removed");

        members
            .iter()
            .filter_map(|member| {
                let membership_id = member.get("id")?.as_str()?.parse().ok()?;
                let principal = member.get("principal")?;
                let status = member.get("status").and_then(|value| value.as_str());
                Some(Self {
                    organization_id,
                    org_id: member
                        .get("org_id")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    membership_id,
                    principal_id: principal.get("principal_id")?.as_str()?.parse().ok()?,
                    actor_type: principal.get("type")?.as_str()?.to_owned(),
                    actor_id: principal.get("public_id")?.as_str()?.to_owned(),
                    active: !removed && status.is_none_or(|status| status == "active"),
                    organization_role: member
                        .get("org_role")
                        .and_then(|value| value.as_str())
                        .map(str::to_owned),
                    version: member
                        .get("version")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or_default(),
                    authorization_epoch: member
                        .get("authorization_epoch")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or_default(),
                    occurred_at: event.occurred_at,
                })
            })
            .filter(|change| !change.org_id.is_empty())
            .collect()
    }
}
