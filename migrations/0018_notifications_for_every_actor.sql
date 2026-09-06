-- Notifications belong to every actor, not only to Silicons.
--
-- UNDERSTANDING.md now reads: "When a new silicon/carbon signs into the system
-- they can also configure their webhook endpoint." The original schema pinned
-- both notification tables to Silicons through a generated `actor_type` column
-- and required the endpoint to be a Silicon Hook ingress URL. Both are lifted
-- here, and the settings table takes the name it should always have had.
--
-- Delivery is unchanged, and still follows the contract's "Hook for notifying"
-- section: the assigner of a delegated todo is the one notified. What widens is
-- who may hold a webhook and a subscription.

ALTER TABLE commit.silicon_notification_settings
    DROP CONSTRAINT silicon_notification_settings_actor_fk,
    DROP COLUMN silicon_actor_type;

ALTER TABLE commit.todo_notification_subscriptions
    DROP CONSTRAINT todo_notification_subscriptions_actor_fk,
    DROP COLUMN silicon_actor_type;

ALTER TABLE commit.silicon_notification_settings
    RENAME COLUMN silicon_principal_id TO principal_id;
ALTER TABLE commit.todo_notification_subscriptions
    RENAME COLUMN silicon_principal_id TO principal_id;

ALTER TABLE commit.silicon_notification_settings
    RENAME TO notification_settings;

-- The actor must still exist in this organization; it simply need not be a
-- Silicon any more.
ALTER TABLE commit.notification_settings
    ADD CONSTRAINT notification_settings_actor_fk
        FOREIGN KEY (organization_id, principal_id)
        REFERENCES commit.actor_projection (organization_id, principal_id)
        ON DELETE RESTRICT;

ALTER TABLE commit.todo_notification_subscriptions
    ADD CONSTRAINT todo_notification_subscriptions_actor_fk
        FOREIGN KEY (organization_id, principal_id)
        REFERENCES commit.actor_projection (organization_id, principal_id)
        ON DELETE RESTRICT;

-- An endpoint is now whatever the subscriber runs, so the stored form is any
-- canonical absolute HTTPS URL. Host safety, user information, ports, and
-- fragments are still enforced in the domain, which is a URL parser and can
-- judge them; PostgreSQL is not, and only guards the storage shape.
ALTER TABLE commit.notification_settings
    DROP CONSTRAINT silicon_notification_settings_webhook_format,
    ADD CONSTRAINT notification_settings_webhook_format CHECK (
        webhook_url IS NULL
        OR (
            webhook_url = btrim(webhook_url)
            AND octet_length(webhook_url) BETWEEN 1 AND 2048
            AND webhook_url ~ '^https://[^/?#@]+'
            AND webhook_url !~ '[[:cntrl:]]'
            AND strpos(webhook_url, '#') = 0
        )
    );

ALTER TABLE commit.notification_settings
    RENAME CONSTRAINT silicon_notification_settings_rule_consistency
    TO notification_settings_rule_consistency;
ALTER TABLE commit.notification_settings
    RENAME CONSTRAINT silicon_notification_settings_positive_version
    TO notification_settings_positive_version;
ALTER TABLE commit.notification_settings
    RENAME CONSTRAINT silicon_notification_settings_timestamp_order
    TO notification_settings_timestamp_order;

COMMENT ON TABLE commit.notification_settings IS
    'Per-actor webhook endpoint and list-wide subscription. Carbons and Silicons alike.';
COMMENT ON COLUMN commit.notification_settings.webhook_url IS
    'Subscriber-owned absolute HTTPS endpoint Commit posts to. Commit stores no signing secret for it.';
COMMENT ON TABLE commit.todo_notification_subscriptions IS
    'Versioned per-todo override resources; a retained NULL scope is an unsubscribe tombstone.';

CREATE OR REPLACE FUNCTION commit_private.preserve_silicon_notification_settings_identity()
RETURNS trigger
LANGUAGE plpgsql
AS $function$
BEGIN
    IF NEW.organization_id IS DISTINCT FROM OLD.organization_id
        OR NEW.principal_id IS DISTINCT FROM OLD.principal_id
        OR NEW.created_at IS DISTINCT FROM OLD.created_at
    THEN
        RAISE EXCEPTION 'notification settings identity is immutable'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$function$;

CREATE OR REPLACE FUNCTION commit_private.preserve_todo_notification_subscription_identity()
RETURNS trigger
LANGUAGE plpgsql
AS $function$
BEGIN
    IF NEW.organization_id IS DISTINCT FROM OLD.organization_id
        OR NEW.principal_id IS DISTINCT FROM OLD.principal_id
        OR NEW.todo_id IS DISTINCT FROM OLD.todo_id
        OR NEW.created_at IS DISTINCT FROM OLD.created_at
    THEN
        RAISE EXCEPTION 'todo notification subscription identity is immutable'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$function$;

REVOKE ALL ON TABLE commit.notification_settings FROM PUBLIC;
