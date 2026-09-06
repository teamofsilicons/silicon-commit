# Silicon Commit backend

Silicon Commit is the organization-scoped work manager for Carbons and
Silicons: todos for everyone, projects for Silicons, subscriber-owned webhook
notifications, and sandboxed testing environments.

The product intent lives in [`UNDERSTANDING.md`](./UNDERSTANDING.md) and is the
only source of truth. The HTTP contract is [`openapi.yaml`](./openapi.yaml);
the guides for every interface are in [`docs/`](./docs/README.md).

This repository is a workspace of three crates:

| Crate | What it is |
| --- | --- |
| `silicon-commit` | The service: API, worker, and migrator. |
| [`silicon-commit-client`](./crates/client) | The Rust client, and the primary interface to Commit. |
| [`silicon-commit-cli`](./crates/cli) | The `commit` CLI, built on that client. |

## Architecture

Commit is a modular monolith with three processes:

- `commit-api` serves the stateless Axum API.
- `commit-worker` delivers transactional-outbox notifications and performs
  retention maintenance.
- `commit-migrate` applies embedded forward PostgreSQL migrations with a
  separately privileged database credential.

PostgreSQL is the consistency boundary. Every domain relationship is qualified
by IAM's internal organization UUID. IAM is consulted online for request
authentication and current membership; its local identity projection retains
stable relationship keys but never grants authority. Before any product data
access, Commit checks the freshly verified organization and actor against both
directions of every retained public/internal identity mapping. Todo
notifications that match an assigning Silicon's subscription are committed to
an outbox with an immutable destination snapshot and delivered to Hook at least
once.

Claim batch size and outbound Hook concurrency are configured independently;
the smaller value bounds each leased delivery set so a backlog cannot create
unbounded request fan-out or leave claimed events waiting behind a local queue.

## Local development

Requirements are Rust 1.98 and PostgreSQL 16 or newer.

```sh
docker compose up -d postgres
cp .env.example .env
set -a && . ./.env && set +a
cargo run --bin commit-migrate
cargo run --bin commit-api
```

For isolated local HTTP work, `COMMIT_AUTH_MODE=trusted_headers` accepts the
documented development identity headers. That mode is rejected when
`COMMIT_ENVIRONMENT=production`.

Run the complete local quality gate with:

```sh
make check
make test
```

## Runtime endpoints

- `GET /healthz` reports process liveness.
- `GET /readyz` checks the replica's PostgreSQL dependency. Required adapter
  configuration is validated before startup; remote availability is monitored
  at the deployment and worker layers. Both probes remain outside product
  request admission and timeout middleware, so a saturated API replica can
  still be observed accurately.
- `GET /api/v1/version` reports the service build version.
- The product operations are mounted below `/api/v1` exactly as described by
  `openapi.yaml`.
- `POST /webhook/` receives Silicon IAM's signed events. It sits outside
  `/api/v1` and outside the product authentication boundary, because IAM signs
  the exact bytes it posts.

## Security model

- Every request presents one IAM access token, verified online by IAM through
  the official `silicon-iam-client` crate. There is no offline validation, no
  cached authorization, and no delegated (on-behalf-of) credential: IAM exposes
  no such grant to an application of Commit's shape.
- `X-Org-ID` is matched to the verified active IAM membership. Existing
  organization, principal, membership, actor-type, and public-ID projections
  must agree exactly before any read or write.
- Organization owners have management authority. IAM admins need explicit
  `commit.todos.manage` or `commit.projects.manage` capabilities.
- All resource lookups are organization-qualified and return scoped absence.
- Todo attachments are canonical HTTPS URLs, validated and stored. Commit does
  not upload, host, sign, or expand them.
- Assignees resolve against Commit's own membership directory, which is written
  only from IAM introspection and IAM's signed events, and fails closed for a
  member Commit has never observed. See [`docs/iam.md`](./docs/iam.md) for why
  a directory read is not available to an application token.
- A testing environment's root key is stored encrypted under a key bound to
  that environment and to the secret's role, so a ciphertext cannot be moved
  between environments or between fields. A presented key is resolved by digest
  and then compared in constant time.
- Notification settings belong to the authenticated Silicon. Hook endpoints
  are optional, actor-bound public ingress URLs; Commit stores no endpoint
  signing secret. Per-todo rules exclusively override the list rule until a
  null override restores list-wide fallback.
- Secrets, authorization headers, bodies, and provider payloads are excluded
  from telemetry.

Commit fails closed whenever an authority boundary is unavailable.

## Configuration

`.env.example` lists the primary settings. `COMMIT_ENVIRONMENT` is required by
all three binaries. The API accepts `COMMIT_PUBLIC_BASE_URL` only at the exact
`/api/v1/` mount, without a prefix, query, or fragment, so generated `Location`
headers cannot drift from the published routes. Production additionally
enforces:

- HTTPS for the public base URL and each platform adapter used by the process;
- exactly one `sslmode=verify-full` or `ssl-mode=verify-full` parameter in each
  runtime or migrator PostgreSQL URL;
- real IAM authentication rather than trusted headers for the API;
- a configured internal Hook publication endpoint and service credential for
  the worker.

Production API and worker deployments should use separate environment and
secret sets. `commit-api` reads the IAM application credentials and the webhook
signing secret but not the Hook service token. `commit-worker` reads Hook
configuration but not the IAM application secrets, the API authentication mode,
or listener settings. Both read testing-environment settings when the feature
is configured: the API to serve environments, the worker to expire them. Both
retain the shared database, domain-limit, retention, provider-timeout, and
worker-policy validation used by the application services.

API and worker replicas use `COMMIT_DATABASE_URL`. Only the one-shot migration
job should receive `COMMIT_MIGRATOR_DATABASE_URL` and the exact
`COMMIT_SCHEMA_OWNER` role name. The migration process requires both
`session_user` and `current_user` to match that role, and verifies ownership of
all Commit schemas, relations, types, routines, and SQLx's migration ledger
before and after applying migrations. Commit requires a dedicated database.
Infrastructure provisions three distinct, environment-specific principals:
the migration/schema owner, an API role, and a worker role. Application
migrations never create cluster roles or assign memberships.

After every migration rollout, a database administrator applies the checked-in
grant contract with the environment's role names:

```sh
psql "$COMMIT_MIGRATOR_DATABASE_URL" \
  --set=database_name=silicon_commit \
  --set=schema_owner=silicon_commit_migrator \
  --set=api_role=silicon_commit_api_production \
  --set=worker_role=silicon_commit_worker_production \
  --file=deploy/postgres_runtime_grants.sql
```

The administrator must control the database and be allowed to alter the schema
owner's default privileges. The template validates existing distinct roles and
ownership of every application schema, relation (including sequences and the
SQLx ledger), type, and routine. API and worker roles must be dedicated
non-superuser, non-owner roles with no broader inherited memberships; revoking
an object's direct grant cannot neutralize owner authority or authority
inherited from a more powerful role.

The template removes implicit PUBLIC database/schema access, denies
runtime access to `public` and `commit_private`, and grants the API and worker
separate least-privilege table/column maps. The schema owner alone retains
`public` access because SQLx stores `public._sqlx_migrations` there. Future
objects remain inaccessible until the template is reviewed, extended, and
rerun; this makes each schema addition an explicit runtime-privilege decision.

Retention redaction and deletion are exposed to the worker only through the
schema-owner-defined `commit.run_retention_pass(integer)` capability. The
`SECURITY DEFINER` function fixes its search path, validates its bounded batch,
and is revoked from `PUBLIC`; the worker has no direct retention DML over
product, audit, replay, or attachment tables.

Migration sessions use `public,pg_catalog`. API and worker sessions use
`commit,pg_catalog`; application SQL is schema-qualified and never relies on a
writable `public` namespace.

Each worker maintenance interval starts a draining cycle, not a single batch.
The cycle commits and cooperatively yields after every bounded pass, continuing
while any statement filled its configured batch. It stops when a pass is below
the bound or after 128 passes; reaching that safety budget is logged and the
next interval resumes the backlog. Notification polling continues alongside
the maintenance task. On shutdown the worker stops starting new batches and
drains current outbox and retention jobs for up to
`COMMIT_SHUTDOWN_TIMEOUT_SECONDS` (30 seconds by default). It then cancels any
remainder: an unfinished retention transaction rolls back, while leased outbox
events become recoverable after their finite lease expires.

Retention periods become immutable row deadlines when their clocks start:
todo content at soft deletion, audit/activity history at insertion, and outbox
evidence at delivery or dead-lettering. Later configuration changes apply only
to future rows. Idempotency responses have a 24-hour minimum and may not outlive
todo content; delivered outbox evidence has a 30-day minimum, and dead-letter
evidence has a 90-day minimum. PostgreSQL constraints independently enforce the
two terminal outbox minima. Once an outbox event is delivered or dead-lettered,
PostgreSQL rejects every later update; the bounded retention capability is the
only path that removes it after its stored deadline.

Todo idempotency records carry an organization-qualified `todo_id`. A deleted
todo's title/description, notes, attachments, and activity change details are
not purged while any linked replay remains live according to PostgreSQL's
clock. This persisted gate survives API/worker configuration drift and later
retention reductions; `/todos` creation, todo updates (including no-op
responses), and note creation all write the link atomically with their response.
DELETE has no stored response body, while any earlier linked responses continue
to protect content until they expire.

Delegated-todo events retain the originating request ID and the mutation-time
webhook/rule decision in their immutable payload and routing columns. A later
unsubscription or webhook replacement affects only future mutations. The
worker promotes the original correlation to Hook's top-level `trace_id` on
every attempt and uses the stable event UUID as Hook's `Idempotency-Key`, so
retries remain both traceable and deduplicatable.

## Cross-service release gates

Commit's own behavior is implemented and fail-closed. A production platform
release still requires these contracts from the sibling services:

- IAM needs a directory read an application token may perform, or a dedicated
  visibility lookup for one target member. Measured on 2026-09-06 against IAM
  1.2.1, an application token is refused (403) by every directory read even
  when the application holds `memberships.read`. Commit works within that today
  by projecting members from introspection and signed IAM events, and refusing
  to assign work to anyone it has never observed. Until IAM changes, a member
  who has never used Commit becomes assignable only after signing in once or
  after IAM delivers an event naming them.
- IAM's closed capability catalog must add `commit.todos.manage` and
  `commit.projects.manage` before non-owner admins can receive those powers.
- Hook must publish the authenticated internal event-ingress contract configured
  by `COMMIT_HOOK_PUBLISH_URL`, including payload-version-2 snapshotted webhook
  and subscription-routing metadata. Outbox events remain durable when it is
  absent or unavailable.

Commit's own behavior is complete and fail-closed against each of these.

## Deployment

The OCI image contains all three binaries and runs as an unprivileged user.
Override the image command with `commit-worker` or `commit-migrate` for those
roles. Build release images with the source revision embedded in the public
version response, for example:

```sh
docker build \
  --build-arg GIT_COMMIT_SHA="$(git rev-parse HEAD)" \
  --tag silicon-commit:0.1.0 \
  .
```

Run migrations as a release step before rolling out compatible API and worker
replicas, then apply `deploy/postgres_runtime_grants.sql` before starting the
new runtime version. API startup never mutates the schema.
