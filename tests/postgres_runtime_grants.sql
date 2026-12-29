\set ON_ERROR_STOP on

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

SELECT has_schema_privilege(:'api_role', 'commit', 'USAGE')
       AND NOT has_schema_privilege(:'api_role', 'public', 'USAGE')
       AND has_table_privilege(:'api_role', 'commit.todos', 'SELECT')
       AND has_table_privilege(:'api_role', 'commit.projects', 'SELECT')
       AND has_table_privilege(
           :'api_role',
           'commit.silicon_notification_settings',
           'SELECT, INSERT, UPDATE'
       )
       AND has_table_privilege(
           :'api_role',
           'commit.todo_notification_subscriptions',
           'SELECT, INSERT, UPDATE'
       )
       AND has_table_privilege(:'api_role', 'commit.outbox_events', 'INSERT')
       AND NOT has_table_privilege(:'api_role', 'commit.outbox_events', 'UPDATE')
       AND has_type_privilege(:'api_role', 'commit.notification_scope', 'USAGE')
       AND has_type_privilege(
           :'api_role',
           'commit.notification_subscription_level',
           'USAGE'
       )
       AND has_table_privilege(:'api_role', 'commit.accounts', 'SELECT, INSERT, UPDATE')
       AND NOT has_table_privilege(:'api_role', 'commit.accounts', 'DELETE')
       AND has_table_privilege(:'api_role', 'commit.accounts_webhook_events', 'SELECT, INSERT')
       AND NOT has_table_privilege(:'api_role', 'commit.accounts_webhook_events', 'UPDATE')
       AND has_table_privilege(:'api_role', 'commit.silicon_allowed_accounts', 'SELECT, INSERT, DELETE')
       AND has_function_privilege(:'api_role', 'commit.in_circle(text,text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.circle_of(text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.list_circle(text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.list_boards(text,text[])', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.list_access(text,text[])', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.list_todos(text[],uuid[],uuid[],uuid[])', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.project_writable(uuid,text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.project_access(uuid,text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.todo_access(uuid,text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.may_reach(text,text)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.forget_account(text,timestamptz,text,bigint,bigint)', 'EXECUTE')
       -- IAM-era and Honeycomb objects keep their data but are out of the runtime's reach.
       AND NOT has_table_privilege(:'api_role', 'commit.actor_projection', 'SELECT')
       AND NOT has_table_privilege(:'api_role', 'commit.organization_projection', 'SELECT')
       AND NOT has_table_privilege(:'api_role', 'commit.testing_environments', 'SELECT')
       AND NOT has_table_privilege(:'api_role', 'commit.testing_organizations', 'SELECT')
       AND NOT has_table_privilege(:'api_role', 'commit.iam_webhook_events', 'SELECT')
       AND NOT has_table_privilege(:'api_role', 'commit.honeycomb_environments', 'SELECT')
       AND NOT has_function_privilege(:'api_role', 'commit.clean_testing_environment(uuid,text)', 'EXECUTE')
       AND NOT has_schema_privilege(:'api_role', 'commit_private', 'USAGE')
       AND has_table_privilege(:'api_role', 'commit.project_versions', 'SELECT, INSERT, DELETE')
       AND has_table_privilege(:'api_role', 'commit.email_preferences', 'SELECT, INSERT, UPDATE')
       AND NOT has_table_privilege(:'api_role', 'commit.telemetry_events', 'SELECT, INSERT, UPDATE, DELETE')
       AND NOT has_function_privilege(:'api_role', 'commit.reset_discovered_testing_environment(uuid,bigint)', 'EXECUTE')
       AND has_function_privilege(:'api_role', 'commit.admit_contract(integer,boolean)', 'EXECUTE')
       AND NOT has_function_privilege(:'api_role', 'commit.claim_email()', 'EXECUTE')
       AND NOT has_table_privilege(:'api_role', 'commit.honeycomb_operations', 'SELECT')
       AND NOT has_function_privilege(:'api_role', 'commit.finish_honeycomb_operation(uuid,uuid,text,boolean)', 'EXECUTE')
       AND NOT has_function_privilege(:'api_role', 'commit.honeycomb_activity_outbox()', 'EXECUTE')
       AS api_grants_match
\gset

\if :api_grants_match
\else
  \echo 'API runtime grants do not match the reviewed contract'
  \quit 3
\endif

SELECT has_schema_privilege(:'worker_role', 'commit', 'USAGE')
       AND NOT has_schema_privilege(:'worker_role', 'public', 'USAGE')
       AND has_table_privilege(:'worker_role', 'commit.outbox_events', 'SELECT')
       AND has_column_privilege(
           :'worker_role',
           'commit.outbox_events',
           'status',
           'UPDATE'
       )
       AND has_column_privilege(
           :'worker_role',
           'commit.outbox_events',
           'purge_after',
           'UPDATE'
       )
       AND NOT has_column_privilege(
           :'worker_role',
           'commit.outbox_events',
           'payload',
           'UPDATE'
       )
       AND NOT has_column_privilege(
           :'worker_role',
           'commit.outbox_events',
           'updated_at',
           'UPDATE'
       )
       AND NOT has_column_privilege(
           :'worker_role',
           'commit.outbox_events',
           'webhook_url',
           'UPDATE'
       )
       AND NOT has_table_privilege(
           :'worker_role',
           'commit.silicon_notification_settings',
           'SELECT'
       )
       AND NOT has_table_privilege(
           :'worker_role',
           'commit.todo_notification_subscriptions',
           'SELECT'
       )
       AND has_type_privilege(:'worker_role', 'commit.notification_scope', 'USAGE')
       AND has_type_privilege(
           :'worker_role',
           'commit.notification_subscription_level',
           'USAGE'
       )
       AND NOT has_table_privilege(:'worker_role', 'commit.todos', 'SELECT')
       AND NOT has_column_privilege(:'worker_role', 'commit.todos', 'title', 'UPDATE')
       AND NOT has_table_privilege(:'worker_role', 'commit.todo_activity', 'SELECT')
       AND NOT has_table_privilege(:'worker_role', 'commit.todo_notes', 'DELETE')
       AND NOT has_table_privilege(:'worker_role', 'commit.todo_attachments', 'DELETE')
       AND NOT has_table_privilege(:'worker_role', 'commit.audit_events', 'DELETE')
       AND NOT has_table_privilege(:'worker_role', 'commit.idempotency_records', 'DELETE')
       AND NOT has_table_privilege(:'worker_role', 'commit.outbox_events', 'DELETE')
       AND has_function_privilege(
           :'worker_role',
           'commit.run_retention_pass(integer)',
           'EXECUTE'
       )
       AND NOT has_table_privilege(:'worker_role', 'commit.projects', 'SELECT')
       AND NOT has_schema_privilege(:'worker_role', 'commit_private', 'USAGE')
       AND NOT has_table_privilege(:'worker_role', 'commit.telemetry_events', 'SELECT, INSERT, UPDATE, DELETE')
       AND has_function_privilege(:'worker_role', 'commit.claim_email()', 'EXECUTE')
       AND has_function_privilege(:'worker_role', 'commit.next_delivery_in()', 'EXECUTE')
       AND NOT has_function_privilege(:'api_role', 'commit.next_delivery_in()', 'EXECUTE')
       AND has_function_privilege(:'worker_role', 'commit.lock_notification_access(uuid)', 'EXECUTE')
       AND NOT has_table_privilege(:'worker_role', 'commit.email_preferences', 'SELECT')
       AND NOT has_table_privilege(:'worker_role', 'commit.email_jobs', 'INSERT')
       AND has_column_privilege(:'worker_role', 'commit.accounts', 'uuid', 'SELECT')
       AND has_column_privilege(:'worker_role', 'commit.accounts', 'public_id', 'SELECT')
       AND has_column_privilege(:'worker_role', 'commit.accounts', 'status', 'SELECT')
       AND NOT has_column_privilege(:'worker_role', 'commit.accounts', 'email', 'SELECT')
       AND NOT has_table_privilege(:'worker_role', 'commit.accounts', 'UPDATE')
       AND NOT has_table_privilege(:'worker_role', 'commit.silicon_allowed_accounts', 'SELECT')
       AND NOT has_function_privilege(:'worker_role', 'commit.forget_account(text,timestamptz,text,bigint,bigint)', 'EXECUTE')
       AND NOT has_table_privilege(:'worker_role', 'commit.actor_projection', 'SELECT')
       AND NOT has_function_privilege(:'worker_role', 'commit.honeycomb_activity_outbox()', 'EXECUTE')
       AND NOT has_function_privilege(:'worker_role', 'commit.testing_delivery_allowed(uuid)', 'EXECUTE')
       AND NOT has_table_privilege(:'worker_role', 'commit.honeycomb_environments', 'SELECT')
       AND NOT has_function_privilege(:'worker_role', 'commit.finish_honeycomb_operation(uuid,uuid,text,boolean)', 'EXECUTE')
       AS worker_grants_match
\gset

\if :worker_grants_match
\else
  \echo 'worker runtime grants do not match the reviewed contract'
  \quit 3
\endif

SELECT NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_namespace AS namespace
           JOIN pg_catalog.pg_roles AS owner ON owner.oid = namespace.nspowner
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND owner.rolname IN (:'api_role', :'worker_role')
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_class AS relation
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = relation.relnamespace
           JOIN pg_catalog.pg_roles AS owner ON owner.oid = relation.relowner
           WHERE (
               namespace.nspname IN ('commit', 'commit_private')
               OR (
                   namespace.nspname = 'public'
                   AND relation.relname = '_sqlx_migrations'
               )
           )
             AND owner.rolname IN (:'api_role', :'worker_role')
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_type AS app_type
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = app_type.typnamespace
           JOIN pg_catalog.pg_roles AS owner ON owner.oid = app_type.typowner
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND app_type.typisdefined
             AND owner.rolname IN (:'api_role', :'worker_role')
       )
       AND NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_proc AS routine
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = routine.pronamespace
           JOIN pg_catalog.pg_roles AS owner ON owner.oid = routine.proowner
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND owner.rolname IN (:'api_role', :'worker_role')
       ) AS runtime_roles_own_no_application_objects
\gset

\if :runtime_roles_own_no_application_objects
\else
  \echo 'a runtime role owns a Commit application object'
  \quit 3
\endif

SELECT NOT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_proc AS routine
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = routine.pronamespace
           WHERE namespace.nspname IN ('commit', 'commit_private')
             AND has_function_privilege('public', routine.oid, 'EXECUTE')
       ) AS functions_are_not_for_everybody
\gset

\if :functions_are_not_for_everybody
\else
  \echo 'everybody may run a Commit function'
  \quit 3
\endif

-- CHECK rules, column defaults, generated columns and indexes run their functions as the user who writes the row. So
-- whoever may write a table must be allowed to run every function that the table uses.
WITH uses AS (
    SELECT conrelid AS table_id, 'pg_constraint'::regclass AS kind, oid AS id, 'INSERT, UPDATE' AS writes
    FROM pg_catalog.pg_constraint
    WHERE contype = 'c' AND conrelid <> 0
    UNION ALL
    -- A default counts for new rows only, a generated column for changed ones too.
    SELECT adrelid, 'pg_attrdef'::regclass, pg_attrdef.oid,
           CASE WHEN attgenerated = '' THEN 'INSERT' ELSE 'INSERT, UPDATE' END
    FROM pg_catalog.pg_attrdef
    JOIN pg_catalog.pg_attribute ON attrelid = adrelid AND attnum = adnum
    UNION ALL
    SELECT indrelid, 'pg_class'::regclass, indexrelid, 'INSERT, UPDATE'
    FROM pg_catalog.pg_index
), missing AS (
    SELECT DISTINCT format('%s writes %s but may not run %s', role.name, uses.table_id::regclass,
                           needed.refobjid::regprocedure) AS line
    FROM uses
    JOIN pg_catalog.pg_class AS written
      ON written.oid = uses.table_id AND written.relnamespace = 'commit'::regnamespace
    JOIN pg_catalog.pg_depend AS needed
      ON needed.classid = uses.kind AND needed.objid = uses.id AND needed.refclassid = 'pg_proc'::regclass
    CROSS JOIN (VALUES (:'api_role'), (:'worker_role')) AS role(name)
    WHERE has_any_column_privilege(role.name, uses.table_id, uses.writes)
      AND NOT has_function_privilege(role.name, needed.refobjid, 'EXECUTE')
)
SELECT count(*) = 0 AS written_tables_can_run_their_functions,
       coalesce(string_agg(line, '; ' ORDER BY line), '') AS missing_function_rights
FROM missing
\gset

\if :written_tables_can_run_their_functions
\else
  \warn :missing_function_rights
  \quit 3
\endif

BEGIN;
SET LOCAL ROLE :"api_role";
SET LOCAL search_path TO commit, pg_catalog;
SELECT count(*) FROM commit.todos;
SELECT count(*) FROM commit.silicon_notification_settings;
SELECT count(*) FROM commit.todo_notification_subscriptions;
ROLLBACK;

BEGIN;
SET LOCAL ROLE :"worker_role";
SET LOCAL search_path TO commit, pg_catalog;
SELECT count(*) FROM commit.outbox_events;
SELECT count(recipient.public_id)
  FROM commit.outbox_events AS event
  JOIN commit.accounts AS recipient ON recipient.uuid = event.recipient_silicon_account;
SELECT * FROM commit.run_retention_pass(1);
ROLLBACK;

BEGIN;
SET LOCAL ROLE :"api_role";
SET LOCAL search_path TO commit, pg_catalog;
SELECT count(*) FROM commit.accounts;
SELECT commit.in_circle('a', 'b'), commit.may_reach('a', 'b');
SELECT count(*) FROM commit.todos AS todo WHERE commit.todo_access(todo.id, 'a');
ROLLBACK;

\set ON_ERROR_STOP off
BEGIN;
SET LOCAL ROLE :"worker_role";
UPDATE commit.todos SET title = title WHERE false;
\set worker_todo_update_sqlstate :SQLSTATE
ROLLBACK;

BEGIN;
SET LOCAL ROLE :"worker_role";
UPDATE commit.todo_activity SET changes = '{}'::jsonb WHERE false;
\set worker_activity_update_sqlstate :SQLSTATE
ROLLBACK;

BEGIN;
SET LOCAL ROLE :"worker_role";
SELECT count(*) FROM commit.silicon_notification_settings;
\set worker_notification_settings_select_sqlstate :SQLSTATE
ROLLBACK;

BEGIN;
SET LOCAL ROLE :"worker_role";
UPDATE commit.outbox_events SET webhook_url = webhook_url WHERE false;
\set worker_routing_snapshot_update_sqlstate :SQLSTATE
ROLLBACK;
\set ON_ERROR_STOP on

SELECT :'worker_todo_update_sqlstate' = '42501'
       AND :'worker_activity_update_sqlstate' = '42501'
       AND :'worker_notification_settings_select_sqlstate' = '42501'
       AND :'worker_routing_snapshot_update_sqlstate' = '42501'
       AS worker_direct_content_mutation_denied
\gset

\if :worker_direct_content_mutation_denied
\else
  \echo 'worker direct todo/activity mutation was not denied'
  \quit 3
\endif

-- Seed one valid terminal row as the schema owner, then prove that the worker's
-- queue-transition columns cannot reopen it or rewrite its stored purge
-- deadline. The surrounding transaction keeps this contract test repeatable.
SELECT 'runtime-grants-' || substr(md5(pg_catalog.gen_random_uuid()::text), 1, 12) AS terminal_fixture_account,
       pg_catalog.gen_random_uuid() AS terminal_fixture_todo_id,
       pg_catalog.gen_random_uuid() AS terminal_fixture_event_id
\gset

BEGIN;
INSERT INTO commit.accounts (uuid, kind, public_id)
VALUES (:'terminal_fixture_account', 'silicon'::commit.actor_type, 'si:' || :'terminal_fixture_account');
INSERT INTO commit.todos (id, title, assigned_by_account, assigned_to_account)
VALUES (
    :'terminal_fixture_todo_id'::uuid,
    'runtime grant terminal fixture',
    :'terminal_fixture_account',
    :'terminal_fixture_account'
);
INSERT INTO commit.outbox_events (
    id,
    todo_id,
    recipient_silicon_account,
    event_type,
    payload,
    status,
    attempt_count,
    delivered_at,
    purge_after
)
VALUES (
    :'terminal_fixture_event_id'::uuid,
    :'terminal_fixture_todo_id'::uuid,
    :'terminal_fixture_account',
    'todo.runtime_grant_test',
    '{}'::jsonb,
    'delivered'::commit.outbox_status,
    1,
    transaction_timestamp(),
    transaction_timestamp() + interval '30 days'
);

SET LOCAL ROLE :"worker_role";
SAVEPOINT before_terminal_reopen;
\set ON_ERROR_STOP off
UPDATE commit.outbox_events
SET status = 'pending',
    delivered_at = NULL,
    purge_after = NULL
WHERE id = :'terminal_fixture_event_id'::uuid;
\set worker_terminal_reopen_sqlstate :SQLSTATE
\set ON_ERROR_STOP on
ROLLBACK TO SAVEPOINT before_terminal_reopen;

SAVEPOINT before_terminal_deadline_rewrite;
\set ON_ERROR_STOP off
UPDATE commit.outbox_events
SET purge_after = purge_after + interval '1 day'
WHERE id = :'terminal_fixture_event_id'::uuid;
\set worker_terminal_deadline_sqlstate :SQLSTATE
\set ON_ERROR_STOP on
ROLLBACK TO SAVEPOINT before_terminal_deadline_rewrite;

SAVEPOINT before_terminal_noop;
\set ON_ERROR_STOP off
UPDATE commit.outbox_events
SET status = status
WHERE id = :'terminal_fixture_event_id'::uuid;
\set worker_terminal_noop_sqlstate :SQLSTATE
\set ON_ERROR_STOP on
ROLLBACK TO SAVEPOINT before_terminal_noop;
ROLLBACK;

SELECT :'worker_terminal_reopen_sqlstate' = '55000'
       AND :'worker_terminal_deadline_sqlstate' = '55000'
       AND :'worker_terminal_noop_sqlstate' = '55000'
       AS worker_terminal_mutation_denied
\gset

\if :worker_terminal_mutation_denied
\else
  \echo 'worker could reopen or rewrite terminal outbox evidence'
  \quit 3
\endif
