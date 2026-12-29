\set ON_ERROR_STOP on

-- Run with psql after every migration rollout as a deployment database
-- administrator that controls the database and may alter the schema owner's
-- default privileges:
--
-- psql "$COMMIT_MIGRATOR_DATABASE_URL" \
--   --set=database_name=silicon_commit \
--   --set=schema_owner=silicon_commit_migrator \
--   --set=api_role=silicon_commit_api_production \
--   --set=worker_role=silicon_commit_worker_production \
--   --file=deploy/postgres_runtime_grants.sql
--
-- The named roles must already exist. This application-owned script never
-- creates, alters, or assigns membership to cluster roles.
--
-- `commit-server migrate` runs this same file itself, as the owner of the
-- database (src/infrastructure/postgres/runtime_rights.rs): the first SELECT up
-- to \gset and everything from BEGIN to COMMIT. Keep it to these two parts, with
-- plain SQL and the four variables in them.

\if :{?database_name}
\else
  \echo 'database_name is required'
  \quit 3
\endif
\if :{?schema_owner}
\else
  \echo 'schema_owner is required'
  \quit 3
\endif
\if :{?api_role}
\else
  \echo 'api_role is required'
  \quit 3
\endif
\if :{?worker_role}
\else
  \echo 'worker_role is required'
  \quit 3
\endif

SELECT current_database() = :'database_name'
       AND :'schema_owner' <> :'api_role'
       AND :'schema_owner' <> :'worker_role'
       AND :'api_role' <> :'worker_role'
       AND (
           SELECT count(*) = 3
           FROM pg_catalog.pg_roles
           WHERE rolname IN (:'schema_owner', :'api_role', :'worker_role')
       )
       AND (
           SELECT count(*) = 2
           FROM pg_catalog.pg_roles AS runtime_role
           WHERE runtime_role.rolname IN (:'api_role', :'worker_role')
             AND NOT runtime_role.rolsuper
             AND NOT runtime_role.rolcreatedb
             AND NOT runtime_role.rolcreaterole
             AND NOT runtime_role.rolreplication
             AND NOT runtime_role.rolbypassrls
             AND runtime_role.oid <> (
                 SELECT database.datdba
                 FROM pg_catalog.pg_database AS database
                 WHERE database.datname = current_database()
             )
             AND NOT EXISTS (
                 SELECT 1
                 FROM pg_catalog.pg_auth_members AS membership
                 WHERE membership.member = runtime_role.oid
             )
       )
       AND (
           SELECT count(*) = 2
           FROM pg_catalog.pg_namespace AS namespace
           JOIN pg_catalog.pg_roles AS owner
             ON owner.oid = namespace.nspowner
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND owner.rolname = :'schema_owner'
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_class AS relation
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = relation.relnamespace
           WHERE (
               namespace.nspname IN ('commit', 'commit_private')
               OR (
                   namespace.nspname = 'public'
                   AND relation.relname = '_sqlx_migrations'
               )
           )
             AND pg_catalog.pg_get_userbyid(relation.relowner) <> :'schema_owner'
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_type AS app_type
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = app_type.typnamespace
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND app_type.typisdefined
             AND pg_catalog.pg_get_userbyid(app_type.typowner) <> :'schema_owner'
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_proc AS routine
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = routine.pronamespace
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND pg_catalog.pg_get_userbyid(routine.proowner) <> :'schema_owner'
       ) AS grant_preconditions_met
\gset

\if :grant_preconditions_met
\else
  \echo 'grant preconditions failed: verify database, complete application-object ownership, and dedicated unprivileged runtime roles'
  \quit 3
\endif

BEGIN;

-- A dedicated Commit database does not rely on PostgreSQL's implicit PUBLIC
-- CONNECT/TEMPORARY grants. The migrator retains CONNECT for future releases.
REVOKE CONNECT, TEMPORARY ON DATABASE :"database_name" FROM PUBLIC;
GRANT CONNECT ON DATABASE :"database_name"
    TO :"schema_owner", :"api_role", :"worker_role";

-- SQLx keeps the migration ledger in public. Only the deployment-owned schema
-- owner needs that namespace; runtime pools use commit,pg_catalog exclusively.
-- This assumes Commit owns a dedicated database, as required by deployment.
REVOKE ALL ON SCHEMA public FROM PUBLIC;
REVOKE ALL ON SCHEMA public FROM :"api_role", :"worker_role";
GRANT USAGE, CREATE ON SCHEMA public TO :"schema_owner";

REVOKE ALL ON SCHEMA commit FROM :"api_role", :"worker_role";
REVOKE ALL ON SCHEMA commit_private FROM :"api_role", :"worker_role";
GRANT USAGE ON SCHEMA commit TO :"api_role", :"worker_role";

REVOKE ALL ON ALL TABLES IN SCHEMA commit FROM :"api_role", :"worker_role";
REVOKE ALL ON ALL SEQUENCES IN SCHEMA commit FROM :"api_role", :"worker_role";
REVOKE ALL
    ON TYPE commit.actor_type,
            commit.todo_status,
            commit.project_status,
            commit.project_entry_type,
            commit.blocker_status,
            commit.todo_activity_type,
            commit.outbox_status,
            commit.notification_scope,
            commit.notification_subscription_level
    FROM :"api_role", :"worker_role";
-- PostgreSQL lets everybody run a new function. The migrations take that away, but a database copied without its
-- rights has it again.
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA commit FROM PUBLIC, :"api_role", :"worker_role";
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA commit_private FROM PUBLIC, :"api_role", :"worker_role";

-- API: Silicon Accounts identities (accounts Commit has seen, the webhook inbox and the
-- Silicon allow-list) and transactional product mutations. The IAM-era projections,
-- testing environments, IAM webhook inbox and Honeycomb tables keep their data but are
-- no longer reachable by either runtime role.
GRANT SELECT, INSERT, UPDATE
    ON TABLE commit.accounts
    TO :"api_role";
GRANT SELECT, INSERT
    ON TABLE commit.accounts_webhook_events
    TO :"api_role";
GRANT SELECT, INSERT, DELETE
    ON TABLE commit.silicon_allowed_accounts
    TO :"api_role";
GRANT SELECT, INSERT, UPDATE
    ON TABLE commit.todos,
             commit.projects,
             commit.project_diaries,
             commit.project_tasks,
             commit.silicon_notification_settings,
             commit.todo_notification_subscriptions
    TO :"api_role";
-- A CHECK rule runs its function as the user who writes the row. Both notification tables, which only the API writes,
-- have a rule with this function. No right to its schema is needed for that.
GRANT EXECUTE
    ON FUNCTION commit_private.todo_status_array_is_unique(commit.todo_status[])
    TO :"api_role";
GRANT SELECT, INSERT, DELETE
    ON TABLE commit.todo_attachments
    TO :"api_role";
GRANT SELECT, INSERT
    ON TABLE commit.todo_notes,
             commit.project_entries
    TO :"api_role";
GRANT SELECT, INSERT, UPDATE
    ON TABLE commit.project_participants
    TO :"api_role";
GRANT INSERT
    ON TABLE commit.todo_activity,
             commit.audit_events,
             commit.outbox_events
    TO :"api_role";
GRANT SELECT, INSERT, DELETE
    ON TABLE commit.idempotency_records
    TO :"api_role";

GRANT SELECT, INSERT ON TABLE commit.project_collaborators TO :"api_role";
GRANT SELECT, INSERT, DELETE ON TABLE commit.project_versions TO :"api_role";
-- The access policy: the custodian circle, project and todo visibility, Silicon reachability.
GRANT EXECUTE
    ON FUNCTION commit.in_circle(text,text),
                commit.circle_of(text),
                commit.project_writable(uuid,text),
                commit.project_access(uuid,text),
                commit.todo_access(uuid,text),
                commit.may_reach(text,text)
    TO :"api_role";
-- account.deleted (Silicon Accounts webhook): one owner-defined, bounded forgetting step.
GRANT EXECUTE
    ON FUNCTION commit.forget_account(text,timestamptz,text,bigint,bigint)
    TO :"api_role";

-- Worker: webhook queue state plus one owner-defined bounded retention
-- capability; no direct content deletion/redaction, project writes, identity
-- mutation, audit insertion, or new product-row creation. It reads only the
-- uuid, current id and link status of a delivery's recipient (unlinked
-- recipients are skipped when claiming).
GRANT SELECT (uuid, public_id, status)
    ON TABLE commit.accounts
    TO :"worker_role";
GRANT SELECT
    ON TABLE commit.outbox_events
    TO :"worker_role";
GRANT UPDATE (
        status,
        attempt_count,
        available_at,
        lease_owner,
        lease_expires_at,
        last_error_code,
        delivered_at,
        dead_lettered_at,
        purge_after
    )
    ON TABLE commit.outbox_events
    TO :"worker_role";
GRANT EXECUTE
    ON FUNCTION commit.run_retention_pass(integer)
    TO :"worker_role";

-- Future objects remain inaccessible until this explicit table map is updated
-- and the template is rerun. Default privileges prevent PUBLIC or stale role
-- grants from silently widening a later migration.
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner" IN SCHEMA commit
    REVOKE ALL ON TABLES FROM PUBLIC, :"api_role", :"worker_role";
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner" IN SCHEMA commit
    REVOKE ALL ON SEQUENCES FROM PUBLIC, :"api_role", :"worker_role";
-- Built-in PUBLIC USAGE/EXECUTE defaults are global. Schema-scoped revokes do
-- not override them, so the dedicated migration role must default closed for
-- every type and routine it creates.
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner"
    REVOKE USAGE ON TYPES FROM PUBLIC, :"api_role", :"worker_role";
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner"
    REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC, :"api_role", :"worker_role";
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner" IN SCHEMA commit
    REVOKE USAGE ON TYPES FROM PUBLIC, :"api_role", :"worker_role";
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner" IN SCHEMA commit
    REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC, :"api_role", :"worker_role";
ALTER DEFAULT PRIVILEGES FOR ROLE :"schema_owner" IN SCHEMA commit_private
    REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC, :"api_role", :"worker_role";

-- Both processes must use the public enums in prepared statements. New enum
-- types stay inaccessible until this explicit contract is extended.
GRANT USAGE
    ON TYPE commit.actor_type,
            commit.todo_status,
            commit.project_status,
            commit.project_entry_type,
            commit.blocker_status,
            commit.todo_activity_type,
            commit.outbox_status,
            commit.notification_scope,
            commit.notification_subscription_level
    TO :"api_role", :"worker_role";


GRANT SELECT ON TABLE commit.contract_versions TO :"api_role";
GRANT EXECUTE ON FUNCTION commit.admit_contract(integer,boolean) TO :"api_role";
GRANT EXECUTE ON FUNCTION commit.sunset_idle_contracts() TO :"api_role", :"worker_role";

GRANT SELECT, INSERT, UPDATE ON commit.email_preferences, commit.email_jobs TO :"api_role";
GRANT UPDATE ON commit.email_jobs TO :"worker_role";
GRANT SELECT (id,attempts) ON commit.email_jobs TO :"worker_role";
GRANT EXECUTE ON FUNCTION commit.claim_email(), commit.next_delivery_in() TO :"worker_role";

GRANT EXECUTE ON FUNCTION commit.lock_notification_access(uuid) TO :"worker_role";

GRANT SELECT, INSERT, UPDATE ON commit.account_lifecycle TO :"api_role";
GRANT SELECT ON commit.effective_email_preferences TO :"api_role", :"worker_role";
GRANT EXECUTE ON FUNCTION commit.current_custodian(text) TO :"api_role", :"worker_role";

GRANT SELECT ON commit.accounts_uuid128_map TO :"api_role", :"worker_role";

GRANT SELECT, INSERT, DELETE ON commit.contact_connections TO :"api_role";
GRANT EXECUTE ON FUNCTION commit.project_access(uuid,text,text[]), commit.project_writable(uuid,text,text[]),
    commit.todo_access(uuid,text,text[]) TO :"api_role";

GRANT SELECT,INSERT,UPDATE ON commit.boards TO :"api_role";
GRANT SELECT,INSERT,UPDATE,DELETE ON commit.board_members,commit.board_categories TO :"api_role";
GRANT SELECT,INSERT ON commit.board_invitations,commit.board_operations TO :"api_role";
GRANT EXECUTE ON FUNCTION commit.board_role(uuid,text,text[]) TO :"api_role";
GRANT EXECUTE ON FUNCTION commit.rename_category(text[],text,text) TO :"api_role";

GRANT EXECUTE ON FUNCTION commit.list_circle(text), commit.list_boards(text,text[]),
    commit.list_access(text,text[]), commit.list_todos(text[],uuid[],uuid[],uuid[]) TO :"api_role";

COMMIT;
