//! IAM identity projection and Commit's local membership directory.

use sqlx::{PgConnection, PgPool, Row as _};
use uuid::Uuid;

use crate::{
    application::ports::{ActiveMember, OrganizationRole, ProviderError, VerifiedActor},
    domain::{Actor, ActorId, ActorType, OrganizationId, PrincipalId, PublicOrganizationId},
    error::AppError,
    infrastructure::clients::iam::MembershipObservation,
};

/// Fails closed when a verified IAM identity contradicts either direction of
/// an already persisted organization or actor mapping.
///
/// An absent projection is valid for a genuinely new tenant and remains
/// insert-on-first-write. Existing history is never read through a remapped
/// public handle or reused internal identifier.
pub(super) async fn assert_consistent(
    pool: &PgPool,
    actor: &VerifiedActor,
) -> Result<(), AppError> {
    let contradiction = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS (
                   SELECT 1
                   FROM commit.organization_projection AS organization
                   WHERE (
                           organization.organization_id = $1
                           OR organization.org_id = $2
                       )
                     AND NOT (
                         organization.organization_id = $1
                         AND organization.org_id = $2
                     )
               )
               OR EXISTS (
                   SELECT 1
                   FROM commit.actor_projection AS projection
                   WHERE projection.organization_id = $1
                     AND (
                         projection.principal_id = $3
                         OR projection.membership_id = $4
                         OR (
                             projection.actor_type = $5
                             AND projection.actor_id = $6
                         )
                     )
                     AND NOT (
                         projection.principal_id = $3
                         AND projection.membership_id = $4
                         AND projection.actor_type = $5
                         AND projection.actor_id = $6
                     )
               )
        "#,
    )
    .bind(actor.organization_id.into_uuid())
    .bind(actor.org_id.as_str())
    .bind(actor.actor.principal_id.into_uuid())
    .bind(actor.membership_id)
    .bind(actor.actor.actor_type)
    .bind(actor.actor.id.as_str())
    .fetch_one(pool)
    .await?;

    if contradiction {
        return Err(AppError::BadGateway);
    }
    Ok(())
}

/// Persists one observed identity mapping without taking a tenant-wide update
/// lock on every request, then fails closed if an existing mapping differs.
pub(super) async fn persist_identity(
    connection: &mut PgConnection,
    organization_id: OrganizationId,
    org_id: &PublicOrganizationId,
    membership_id: Uuid,
    actor: &Actor,
) -> Result<(), AppError> {
    let existing_org_id = sqlx::query_scalar::<_, String>(
        r#"
        SELECT org_id
        FROM commit.organization_projection
        WHERE organization_id = $1
        "#,
    )
    .bind(organization_id.into_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    if let Some(existing_org_id) = existing_org_id {
        if existing_org_id != org_id.as_str() {
            return Err(AppError::BadGateway);
        }
    } else {
        sqlx::query(
            r#"
            INSERT INTO commit.organization_projection (organization_id, org_id)
            VALUES ($1, $2)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(organization_id.into_uuid())
        .bind(org_id.as_str())
        .execute(&mut *connection)
        .await?;

        let organization_matches = sqlx::query_scalar::<_, bool>(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM commit.organization_projection
                WHERE organization_id = $1
                  AND org_id = $2
            )
            "#,
        )
        .bind(organization_id.into_uuid())
        .bind(org_id.as_str())
        .fetch_one(&mut *connection)
        .await?;
        if !organization_matches {
            return Err(AppError::BadGateway);
        }
    }

    let existing_actor = sqlx::query_as::<_, (Uuid, ActorType, String)>(
        r#"
        SELECT membership_id, actor_type, actor_id
        FROM commit.actor_projection
        WHERE organization_id = $1
          AND principal_id = $2
        "#,
    )
    .bind(organization_id.into_uuid())
    .bind(actor.principal_id.into_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    if let Some((existing_membership_id, existing_actor_type, existing_actor_id)) = existing_actor {
        if existing_membership_id != membership_id
            || existing_actor_type != actor.actor_type
            || existing_actor_id != actor.id.as_str()
        {
            return Err(AppError::BadGateway);
        }
        return Ok(());
    }

    sqlx::query(
        r#"
        INSERT INTO commit.actor_projection (
            organization_id,
            principal_id,
            membership_id,
            actor_type,
            actor_id
        )
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(organization_id.into_uuid())
    .bind(actor.principal_id.into_uuid())
    .bind(membership_id)
    .bind(actor.actor_type)
    .bind(actor.id.as_str())
    .execute(&mut *connection)
    .await?;

    let actor_matches = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS (
            SELECT 1
            FROM commit.actor_projection
            WHERE organization_id = $1
              AND principal_id = $2
              AND membership_id = $3
              AND actor_type = $4
              AND actor_id = $5
        )
        "#,
    )
    .bind(organization_id.into_uuid())
    .bind(actor.principal_id.into_uuid())
    .bind(membership_id)
    .bind(actor.actor_type)
    .bind(actor.id.as_str())
    .fetch_one(&mut *connection)
    .await?;
    if !actor_matches {
        return Err(AppError::BadGateway);
    }

    Ok(())
}

/// Applies one authenticated observation of an IAM membership.
///
/// The write is last-writer-wins on IAM's own ordering: an observation whose
/// aggregate version and authorization epoch are both no newer than what is
/// already stored changes nothing, so a replayed or reordered webhook can
/// never revive a stale membership state.
///
/// # Errors
///
/// Returns an error when the observation contradicts retained identity
/// history or the database is unavailable.
pub(super) async fn record_observation(
    pool: &PgPool,
    observation: &MembershipObservation,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    persist_identity(
        &mut tx,
        observation.organization_id,
        &observation.org_id,
        observation.membership_id,
        &observation.actor,
    )
    .await?;

    sqlx::query(
        r#"
        UPDATE commit.actor_projection
        SET membership_status = $3,
            organization_role = $4,
            membership_version = GREATEST(membership_version, $5),
            authorization_epoch = GREATEST(authorization_epoch, $6),
            observed_at = transaction_timestamp()
        WHERE organization_id = $1
          AND principal_id = $2
          AND (membership_version, authorization_epoch) <= ($5, $6)
        "#,
    )
    .bind(observation.organization_id.into_uuid())
    .bind(observation.actor.principal_id.into_uuid())
    .bind(if observation.active {
        "active"
    } else {
        "removed"
    })
    .bind(observation.organization_role.map(role_name))
    .bind(observation.membership_version)
    .bind(observation.authorization_epoch)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// Resolves current members from Commit's projected directory.
///
/// Every requested handle must resolve to an active projected membership.
/// A member Commit has never observed is reported as missing rather than
/// assumed to exist: IAM offers an application no way to check.
///
/// # Errors
///
/// Returns [`ProviderError::NotFound`] when any requested member is unknown or
/// no longer active, and [`ProviderError::Unavailable`] when the directory
/// cannot be read.
pub(super) async fn resolve_members(
    pool: &PgPool,
    org_id: &PublicOrganizationId,
    actor_ids: &[ActorId],
    required_type: Option<ActorType>,
) -> Result<Vec<ActiveMember>, ProviderError> {
    let mut requested = Vec::with_capacity(actor_ids.len());
    for actor_id in actor_ids {
        if !requested.contains(actor_id) {
            requested.push(actor_id.clone());
        }
    }
    if requested.is_empty() {
        return Ok(Vec::new());
    }
    let handles: Vec<&str> = requested.iter().map(ActorId::as_str).collect();

    let rows = sqlx::query(
        r#"
        SELECT projection.organization_id,
               organization.org_id,
               projection.membership_id,
               projection.principal_id,
               projection.actor_type,
               projection.actor_id
        FROM commit.actor_projection AS projection
        JOIN commit.organization_projection AS organization
          USING (organization_id)
        WHERE organization.org_id = $1
          AND projection.actor_id = ANY($2)
          AND projection.membership_status = 'active'
          AND ($3::commit.actor_type IS NULL OR projection.actor_type = $3)
        "#,
    )
    .bind(org_id.as_str())
    .bind(&handles)
    .bind(required_type)
    .fetch_all(pool)
    .await
    .map_err(|_| ProviderError::Unavailable)?;

    let mut resolved: Vec<ActiveMember> = Vec::with_capacity(rows.len());
    for row in rows {
        let actor_id: String = row
            .try_get("actor_id")
            .map_err(|_| ProviderError::InvalidResponse)?;
        let actor_id: ActorId = actor_id
            .parse()
            .map_err(|_| ProviderError::InvalidResponse)?;
        let org_handle: String = row
            .try_get("org_id")
            .map_err(|_| ProviderError::InvalidResponse)?;
        let member = ActiveMember {
            organization_id: OrganizationId::from_uuid(
                row.try_get("organization_id")
                    .map_err(|_| ProviderError::InvalidResponse)?,
            ),
            org_id: org_handle
                .parse()
                .map_err(|_| ProviderError::InvalidResponse)?,
            membership_id: row
                .try_get("membership_id")
                .map_err(|_| ProviderError::InvalidResponse)?,
            actor: Actor::new(
                PrincipalId::from_uuid(
                    row.try_get("principal_id")
                        .map_err(|_| ProviderError::InvalidResponse)?,
                ),
                row.try_get("actor_type")
                    .map_err(|_| ProviderError::InvalidResponse)?,
                actor_id,
            ),
        };
        if resolved
            .iter()
            .any(|existing| existing.actor.id == member.actor.id)
        {
            return Err(ProviderError::InvalidResponse);
        }
        resolved.push(member);
    }

    if resolved.len() != requested.len() {
        return Err(ProviderError::NotFound);
    }
    // Answer in the caller's own request order.
    requested
        .into_iter()
        .map(|actor_id| {
            resolved
                .iter()
                .find(|member| member.actor.id == actor_id)
                .cloned()
                .ok_or(ProviderError::NotFound)
        })
        .collect()
}

const fn role_name(role: OrganizationRole) -> &'static str {
    match role {
        OrganizationRole::Owner => "owner",
        OrganizationRole::Admin => "admin",
        OrganizationRole::Member => "member",
    }
}

/// Records one verified IAM delivery and applies the memberships it carries.
///
/// Deduplication is the receipt insert itself. A repeated `event_id` inserts
/// no row, applies nothing, and reports `false` — the caller still
/// acknowledges, because a duplicate delivery usually means a previous
/// acknowledgement was lost, not that anything is wrong.
///
/// # Errors
///
/// Returns an error when the database is unavailable or a projected identity
/// contradicts retained history.
pub(super) async fn apply_iam_event(
    pool: &PgPool,
    event: &silicon_iam_client::models::WebhookEvent,
    aggregate: Option<&crate::api::webhook::Aggregate>,
    changes: &[crate::api::webhook::MembershipChange],
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    let inserted = sqlx::query(
        r#"
        INSERT INTO commit.iam_event_receipts (
            event_id,
            event_type,
            organization_id,
            aggregate_type,
            aggregate_id,
            aggregate_version,
            occurred_at,
            applied
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        ON CONFLICT (event_id) DO NOTHING
        "#,
    )
    .bind(event.event_id)
    .bind(&event.event_type)
    .bind(event.organization_id)
    .bind(aggregate.map(|aggregate| aggregate.aggregate_type.as_str()))
    .bind(aggregate.map(|aggregate| aggregate.id.as_str()))
    .bind(aggregate.map(|aggregate| aggregate.version))
    .bind(event.occurred_at)
    .bind(!changes.is_empty())
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if inserted == 0 {
        tx.rollback().await?;
        return Ok(false);
    }

    for change in changes {
        apply_membership_change(&mut tx, change).await?;
    }
    tx.commit().await?;
    Ok(!changes.is_empty())
}

async fn apply_membership_change(
    connection: &mut PgConnection,
    change: &crate::api::webhook::MembershipChange,
) -> Result<(), AppError> {
    let actor_type: ActorType = change
        .actor_type
        .parse()
        .map_err(|_| AppError::BadGateway)?;
    let actor_id: ActorId = change.actor_id.parse().map_err(|_| AppError::BadGateway)?;
    let org_id: PublicOrganizationId = change.org_id.parse().map_err(|_| AppError::BadGateway)?;
    let actor = Actor::new(
        PrincipalId::from_uuid(change.principal_id),
        actor_type,
        actor_id,
    );

    persist_identity(
        connection,
        OrganizationId::from_uuid(change.organization_id),
        &org_id,
        change.membership_id,
        &actor,
    )
    .await?;

    // An event that is not strictly newer than what is already projected is
    // dropped: IAM redelivers, and deliveries can arrive out of order.
    sqlx::query(
        r#"
        UPDATE commit.actor_projection
        SET membership_status = $3,
            organization_role = COALESCE($4, organization_role),
            membership_version = GREATEST(membership_version, $5),
            authorization_epoch = GREATEST(authorization_epoch, $6),
            observed_at = transaction_timestamp()
        WHERE organization_id = $1
          AND principal_id = $2
          AND (membership_version, authorization_epoch) <= ($5, $6)
        "#,
    )
    .bind(change.organization_id)
    .bind(change.principal_id)
    .bind(if change.active { "active" } else { "removed" })
    .bind(change.organization_role.as_deref())
    .bind(change.version)
    .bind(change.authorization_epoch)
    .execute(&mut *connection)
    .await?;

    Ok(())
}
