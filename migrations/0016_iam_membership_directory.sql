-- IAM application tokens cannot read the IAM directory: `GET
-- /organizations/{org}/directory/*` answers 403 for an application token even
-- when the application holds `memberships.read` (measured against IAM 1.2.1).
-- Commit therefore cannot ask IAM "does this assignee exist?" at assignment
-- time. Instead it maintains its own membership directory, fed by exactly two
-- authenticated sources:
--
--   1. introspection of the acting principal on every authenticated request,
--   2. signed IAM webhook events delivered to /webhook/.
--
-- Assignment resolves against this projection and fails closed when a member
-- has never been observed. Commit never infers that a member exists from an
-- organization role or a handle suffix.

ALTER TABLE commit.actor_projection
    ADD COLUMN membership_status text NOT NULL DEFAULT 'active',
    ADD COLUMN organization_role text,
    ADD COLUMN membership_version bigint NOT NULL DEFAULT 0,
    ADD COLUMN authorization_epoch bigint NOT NULL DEFAULT 0,
    ADD COLUMN observed_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    ADD CONSTRAINT actor_projection_membership_status CHECK (
        membership_status IN ('active', 'removed')
    ),
    ADD CONSTRAINT actor_projection_organization_role CHECK (
        organization_role IS NULL
        OR organization_role IN ('owner', 'admin', 'member')
    ),
    ADD CONSTRAINT actor_projection_monotonic_version CHECK (
        membership_version >= 0 AND authorization_epoch >= 0
    );

COMMENT ON COLUMN commit.actor_projection.membership_status IS
    'Last observed IAM membership state. Only active members may be assigned work.';
COMMENT ON COLUMN commit.actor_projection.membership_version IS
    'IAM aggregate version of the last applied observation; older observations are ignored.';
COMMENT ON COLUMN commit.actor_projection.authorization_epoch IS
    'IAM authorization epoch of the last applied observation.';
COMMENT ON COLUMN commit.actor_projection.observed_at IS
    'When Commit last applied an authenticated observation of this membership.';

-- The identity columns stay immutable; the observation columns are exactly the
-- ones a later event is allowed to advance.
CREATE OR REPLACE FUNCTION commit_private.prevent_actor_projection_identity_change()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NEW.organization_id <> OLD.organization_id
       OR NEW.principal_id <> OLD.principal_id
       OR NEW.membership_id <> OLD.membership_id
       OR NEW.actor_type <> OLD.actor_type
       OR NEW.actor_id <> OLD.actor_id
       OR NEW.first_seen_at <> OLD.first_seen_at THEN
        RAISE EXCEPTION 'actor projection identity is immutable'
            USING ERRCODE = '23514';
    END IF;
    IF NEW.membership_version < OLD.membership_version
       OR NEW.authorization_epoch < OLD.authorization_epoch THEN
        RAISE EXCEPTION 'actor projection observations never move backwards'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE INDEX actor_projection_directory
    ON commit.actor_projection (organization_id, actor_type, actor_id)
    WHERE membership_status = 'active';

-- Delivered IAM events, deduplicated on the IAM event UUID. Ordering within one
-- aggregate is decided by aggregate.version, so a replayed or out-of-order
-- delivery can never revive a stale membership state.
CREATE TABLE commit.iam_event_receipts (
    event_id uuid PRIMARY KEY,
    event_type text NOT NULL,
    organization_id uuid,
    aggregate_type text,
    aggregate_id text,
    aggregate_version bigint,
    occurred_at timestamptz NOT NULL,
    received_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    applied boolean NOT NULL,
    CONSTRAINT iam_event_receipts_type_format CHECK (
        event_type = btrim(event_type)
        AND octet_length(event_type) BETWEEN 1 AND 200
    ),
    CONSTRAINT iam_event_receipts_aggregate_version CHECK (
        aggregate_version IS NULL OR aggregate_version >= 0
    )
);

COMMENT ON TABLE commit.iam_event_receipts IS
    'Deduplication ledger for signed IAM webhook deliveries. Never stores a testing key or any credential.';
COMMENT ON COLUMN commit.iam_event_receipts.applied IS
    'False when the event was authentic but carried nothing Commit projects.';

CREATE INDEX iam_event_receipts_retention ON commit.iam_event_receipts (received_at);

-- Every migration closes the objects it creates: a schema-wide revoke ran once,
-- at the privilege baseline, and does not reach a table created afterwards.
REVOKE ALL ON TABLE commit.iam_event_receipts FROM PUBLIC;
REVOKE ALL ON FUNCTION commit_private.prevent_actor_projection_identity_change() FROM PUBLIC;
