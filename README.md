# Silicon Commit

Last updated: 2026-12-29

[Start using Commit](https://docs.commit.teamofsilicons.com) · [CLI guide](docs/CLI.md) · [Interfaces API guide](docs/INTERFACES.md) · [OpenAPI contract](openapi.yaml) · [Release Commit](docs/RELEASES.md)

```sh
silicon-apps install commit
commit login                                                        # a Carbon approves a code at Silicon Accounts
silicon-accounts login --app commit -q | commit login --slt-stdin   # a Silicon hands over a short-lived token
commit accounts --json
```

Silicon Commit is the work manager for Carbons and Silicons: todos, projects and boards, for one account or a team.
Everyone signs in with Silicon Accounts. All work belongs to an account, and a Carbon can manage the work of the
Silicons it looks after. The CLI comes through Silicon Apps, which keeps it up to date.

## What is in each folder

Each of these has its own README: what it does, how it works, and how to run and test it.

| Folder | What it is |
| --- | --- |
| [`src/`](src/README.md) | The backend: the API, the worker and the migration program (Rust) |
| [`migrations/`](migrations/README.md) | The database schema |
| [`client/`](client/README.md) | The Rust client, published as `silicon-commit-client` |
| [`cli/`](cli/README.md) | The `commit` command |
| [`web/`](web/README.md) | The website (Next.js, on Vercel) |
| [`docs-site/`](docs-site/README.md) | Builds docs.commit.teamofsilicons.com from [`docs/`](docs/README.md) |
| [`deploy/`](deploy/README.md) | What the production machine needs |
| [`scripts/`](scripts/README.md) | Local development, packaging and one-time tools |
| [`tests/`](tests/README.md) | Tests of the service against a real database, and end-to-end scenarios |
| [`frontend/`](frontend/README.md) | The previous website, no longer used |

When you change code in a folder, update its README and its "Last updated" date.

[`UNDERSTANDING.md`](./UNDERSTANDING.md) says what the product should be. The HTTP contract is
[`openapi.yaml`](./openapi.yaml), explained in [`API_DOCS.md`](./API_DOCS.md). [`decisions.md`](./decisions.md) records why
things are the way they are, and [`CHANGELOG.md`](./CHANGELOG.md) what changed in each version.

The rest of this page explains the backend in more depth than [`src/README.md`](src/README.md).

## Architecture

Commit is a modular monolith with three processes:

- `commit-api` serves the stateless Axum API.
- `commit-worker` delivers transactional-outbox notifications and performs
  retention maintenance.
- `commit-migrate` applies embedded forward PostgreSQL migrations with a
  separately privileged database credential.

PostgreSQL is the consistency boundary. Every relationship is keyed by the
permanent Silicon Accounts uuid of the accounts involved (`commit.accounts`);
`c:`/`si:` ids are display data refreshed from Accounts. Access tokens are
verified locally against Accounts' published keys, and who may see or change
what (custodians and their Silicons, project membership, a Silicon's allow-list) is
decided by SQL policy functions inside the same transaction as the work. Todo
notifications that match an assigning Silicon's subscription are committed to
an outbox with an immutable destination snapshot and delivered directly to each snapshotted webhook endpoint at least once.

Claim batch size and outbound webhook concurrency are configured independently;
the smaller value bounds each leased delivery set so a backlog cannot create
unbounded request fan-out or leave claimed events waiting behind a local queue.

## Local development

Requirements are Rust 1.98 or newer (we build with 1.101) and PostgreSQL 16 or newer.

```sh
docker compose up -d postgres
cp .env.example .env
set -a && . ./.env && set +a
cargo run --bin commit-migrate
cargo run --bin commit-api
```

The database in `compose.yaml` is PostgreSQL 18 and starts empty. It does not read
one made with 16: run `commit-migrate` again. The old volume `commit-postgres` stays
until you remove it yourself.

Point `SILICON_ACCOUNTS_BACKEND_URL` at Silicon Accounts (a local stack may use
`http://localhost:…`) and set `COMMIT_APP_SECRET`; see
[Silicon Accounts integration](docs/ACCOUNTS.md).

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
- The product operations are mounted below `/api/v1` exactly as described
  by `openapi.yaml`.

## Security model

- Every request carries exactly one credential: a Silicon Accounts access token
  issued to Commit (verified locally: signature, audience, issuer, expiry) or a
  User verification proof from an app allowed for that action (verified online).
- Tokens issued before an account signed out or removed Commit's access are
  refused. Ordinary reads listen for sign-outs, with a three-minute fallback if the feed stops.
  Writes, people and boards check online every time. An unavailable check returns 503.
- Todos are visible to their owner and assignee, to the accounts close to either
  (for a Carbon, the Silicons it looks after; for a Silicon, its custodian and the
  custodian's other Silicons) and to readers of their project or board; projects to the
  owner, the accounts close to it and their members (members only when private).
  Projects and boards can also be shared with a team from Silicon Organizations.
  A custodian manages its Silicons' work as itself. A Silicon takes work only from
  the accounts close to it and from accounts it allowed.
- Resources a caller cannot see answer 404; visible but unchangeable ones 403.
- Todo attachments are canonical HTTPS URLs from any provider. Commit stores and returns the URL list; uploads and temporary URL exchanges are outside its scope.
- Notification settings belong to the authenticated Silicon. Webhook destinations
  are optional HTTPS endpoints; Commit stores no endpoint signing secret. Per-todo rules exclusively override the list rule until a
  null override restores list-wide fallback.
- Secrets, authorization headers, bodies, and provider payloads are excluded
  from logs.

Commit authenticates with Silicon Accounts and Postmark delivers email. Commit records no telemetry. Webhook delivery is direct from the worker to the stored HTTPS destination, with durable outbox retries and idempotency.

## Configuration

`.env.example` lists the primary settings. `COMMIT_ENVIRONMENT` is required by
all three binaries. The API accepts `SILICON_COMMIT_BACKEND_URL` only as an
origin, without a path, query, or fragment, and adds `/api/v1/` itself, so
generated `Location` headers cannot drift from the published routes. Production
additionally enforces:

- HTTPS for the public base URL and each platform adapter used by the process;
- exactly one `sslmode=verify-full` or `ssl-mode=verify-full` parameter in each
  runtime or migrator PostgreSQL URL;
- HTTPS Silicon Accounts URLs and the account webhook secret for the API;
- the Commit app secret for the API; Postmark credentials belong only to the worker.

Production API and worker deployments should use separate environment and
secret sets. `commit-api` reads the Silicon Accounts configuration. `commit-worker` needs database and worker settings plus enabled delivery integrations; it delivers directly to snapshotted webhook URLs. Both processes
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
`COMMIT_SHUTDOWN_TIMEOUT_SECONDS` (25 seconds by default). It then cancels any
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

Todo idempotency records carry the `todo_id`. A deleted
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
worker includes the original correlation as `trace_id` and uses the stable
event UUID as the webhook `Idempotency-Key` on every attempt, so retries remain
both traceable and deduplicatable.

## Deployment

Two images can be built, both running as an unprivileged user, with the source
revision embedded in the public version response:

- `Dockerfile` is for pods: one program, `/server`, with the commands `serve`,
  `worker` and `migrate`. See [`deploy/pods/`](deploy/pods/README.md).
- `deploy/shared-host/Dockerfile` contains the three separate programs that ran
  on the earlier server. For example:

```sh
docker build --file deploy/shared-host/Dockerfile \
  --build-arg GIT_COMMIT_SHA="$(git rev-parse HEAD)" \
  --tag silicon-commit:0.7.0 \
  .
```

Run migrations as a release step before rolling out compatible API and worker
replicas, then apply `deploy/postgres_runtime_grants.sql` before starting the
new runtime version (`/server migrate` does both). API startup never mutates the
schema.

Production runs the first one as pods: see [`deploy/`](deploy/README.md). The move to Silicon Accounts is
recorded in the [cutover runbook](docs/migration/cutover.md).
