# Running Commit

Commit is three binaries from one image:

| Binary | Role |
| --- | --- |
| `commit-api` | The HTTP API. |
| `commit-worker` | Notification delivery, retention, and testing-environment expiry. |
| `commit-migrate` | Forward-only schema migrations, run once per release. |

PostgreSQL 16 or newer is the consistency boundary. Commit requires a dedicated
database.

## Databases

Commit uses one database in production, and a **second** one if testing
environments are enabled. They are separate on purpose: test data never shares
a database with the data it is a sandbox for.

| Variable | Used by | Meaning |
| --- | --- | --- |
| `COMMIT_DATABASE_URL` | api, worker | The production database, as a restricted runtime role. |
| `COMMIT_MIGRATOR_DATABASE_URL` | migrate | The schema owner. Only the migration job receives it. |
| `COMMIT_SCHEMA_OWNER` | migrate | The exact owning role name; the migrator refuses any other identity. |
| `COMMIT_TESTING_DATABASE_URL` | api, worker | The testing database. Absent, testing environments are off. |

## Migrations and grants

Two steps, in this order:

1. `commit-migrate`, as the schema owner. It verifies that `session_user` and
   `current_user` both match `COMMIT_SCHEMA_OWNER`, and that it owns every
   Commit schema, relation, type, routine, and the migration ledger — before
   and after applying migrations. It prints nothing on success.
2. `deploy/postgres_runtime_grants.sql`, which grants the API and worker roles
   their explicit, per-table privileges.

The grant template is an explicit map, not a wildcard. **A migration that adds
a table grants nothing until that table is added to the template and the
template is rerun** — deliberately, so a new table cannot silently become
writable by a production process. `tests/postgres_runtime_grants.sql` asserts
the resulting privileges, positive and negative, and runs in CI.

## Production refuses unsafe configuration

With `COMMIT_ENVIRONMENT=production`, Commit rejects at startup:

- `COMMIT_AUTH_MODE=trusted_headers`, the development identity provider;
- a non-HTTPS public base URL or platform adapter URL;
- a database URL without exactly one `sslmode=verify-full`;
- missing IAM application credentials or webhook signing secret.

A misconfigured replica fails to start rather than serving with a weaker
guarantee.

## Health

- `GET /healthz` — process liveness.
- `GET /readyz` — the replica's PostgreSQL dependency, plus migration-checksum
  validation.

Both sit outside product request admission and timeout middleware, so a
saturated replica can still be observed accurately.

## The worker

One worker replica is enough; several are safe. Outbox events are claimed under
finite leases, so a replica that dies has its work recovered after the lease
expires rather than stranding it.

The worker also runs testing-environment retention on its maintenance tick:
environments idle past `COMMIT_TESTING_IDLE_DELETION_SECONDS` are deleted, and
environments past their recovery deadline are destroyed permanently.

## Image

The OCI image contains all three binaries and runs as an unprivileged user.
Override the command with `commit-worker` or `commit-migrate`. Build with the
source revision embedded so `GET /api/v1/version` reports what is actually
deployed.
