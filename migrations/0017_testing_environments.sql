-- Testing environments: control records only.
--
-- This table lives in the production database and is the "isolated table
-- storing the linking" the contract calls for. It holds no test data: every
-- todo, project, note, and outbox row a test environment creates lives in the
-- separate testing database, in a schema private to that environment.
--
-- Every secret here is authenticated-encrypted by the API before it is
-- written, and the root key is additionally stored as a digest so a
-- presented key can be looked up without decrypting anything.

CREATE TABLE commit.testing_environments (
    environment_id uuid PRIMARY KEY,
    organization_id uuid NOT NULL,
    org_id text NOT NULL,
    creator_membership_id uuid NOT NULL,
    creator_actor_type commit.actor_type NOT NULL,
    creator_actor_id text NOT NULL,
    name text NOT NULL,
    description text,
    iam_environment_id uuid NOT NULL,
    iam_app_id text NOT NULL,
    iam_environment_key_ciphertext text NOT NULL,
    iam_app_secret_ciphertext text NOT NULL,
    iam_webhook_secret_ciphertext text,
    iam_webhook_key_version bigint,
    root_key_digest bytea UNIQUE,
    root_key_ciphertext text,
    status text NOT NULL,
    version bigint NOT NULL DEFAULT 1,
    created_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    last_activity_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    deleted_at timestamptz,
    purge_after timestamptz,
    CONSTRAINT testing_environments_organization_fk
        FOREIGN KEY (organization_id)
        REFERENCES commit.organization_projection (organization_id),
    CONSTRAINT testing_environments_non_nil_iam_environment
        CHECK (iam_environment_id <> '00000000-0000-0000-0000-000000000000'::uuid),
    CONSTRAINT testing_environments_name_format CHECK (
        name = btrim(name)
        AND char_length(name) BETWEEN 1 AND 128
    ),
    CONSTRAINT testing_environments_description_length CHECK (
        description IS NULL OR char_length(description) <= 4096
    ),
    CONSTRAINT testing_environments_status
        CHECK (status IN ('active', 'deleted')),
    CONSTRAINT testing_environments_version_positive CHECK (version >= 1),
    -- An active environment always has a usable key; a deleted one never does,
    -- which is what makes deletion revoke access immediately rather than after
    -- the purge window.
    CONSTRAINT testing_environments_active_has_key CHECK (
        (status = 'active')
        = (root_key_digest IS NOT NULL AND root_key_ciphertext IS NOT NULL)
    ),
    CONSTRAINT testing_environments_deleted_has_deadline CHECK (
        (status = 'deleted') = (deleted_at IS NOT NULL AND purge_after IS NOT NULL)
    ),
    CONSTRAINT testing_environments_webhook_pair CHECK (
        (iam_webhook_secret_ciphertext IS NULL) = (iam_webhook_key_version IS NULL)
    ),
    CONSTRAINT testing_environments_webhook_version_positive CHECK (
        iam_webhook_key_version IS NULL OR iam_webhook_key_version >= 1
    )
);

COMMENT ON TABLE commit.testing_environments IS
    'Control records linking a Commit testing environment to its IAM testing environment. Never holds test data.';
COMMENT ON COLUMN commit.testing_environments.root_key_digest IS
    'SHA-256 of the 32-character root key, so a presented key resolves without decrypting every row.';
COMMENT ON COLUMN commit.testing_environments.purge_after IS
    'Deletion is recoverable until this deadline, after which the schema and the record are destroyed.';
COMMENT ON COLUMN commit.testing_environments.last_activity_at IS
    'Last accepted request in the environment. Idleness past the configured window auto-deletes it.';

CREATE INDEX testing_environments_owner
    ON commit.testing_environments (organization_id, created_at DESC);
CREATE INDEX testing_environments_lifecycle
    ON commit.testing_environments (status, last_activity_at, purge_after);

CREATE FUNCTION commit_private.prevent_testing_environment_identity_change()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NEW.environment_id <> OLD.environment_id
       OR NEW.organization_id <> OLD.organization_id
       OR NEW.org_id <> OLD.org_id
       OR NEW.iam_environment_id <> OLD.iam_environment_id
       OR NEW.created_at <> OLD.created_at THEN
        RAISE EXCEPTION 'testing environment identity is immutable'
            USING ERRCODE = '23514';
    END IF;
    IF NEW.version < OLD.version THEN
        RAISE EXCEPTION 'testing environment version never moves backwards'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER testing_environments_preserve_identity
BEFORE UPDATE ON commit.testing_environments
FOR EACH ROW EXECUTE FUNCTION commit_private.prevent_testing_environment_identity_change();

REVOKE ALL ON TABLE commit.testing_environments FROM PUBLIC;
REVOKE ALL ON FUNCTION commit_private.prevent_testing_environment_identity_change() FROM PUBLIC;
