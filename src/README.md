# The Commit service

Last updated: 2026-12-29

## What this is

The backend of Silicon Commit: todos, projects, boards, notifications and email settings for Carbons and Silicons. The
website's server, the `commit` CLI, the Rust client and other apps call it over HTTP. Contract:
[`openapi.yaml`](../openapi.yaml), served at `/api/v1/openapi.yaml`.

One crate, `silicon-commit`, builds these programs from [`bin/`](bin):

| Program | What it does |
| --- | --- |
| `commit-api` | Answers HTTP requests. Never changes the schema. |
| `commit-worker` | Sends queued webhooks and emails, and deletes data whose keeping time is over. |
| `commit-migrate` | Applies [`migrations/`](../migrations/README.md) once per release, then exits. `link-identities` connects data from before Silicon Accounts. |
| `commit-server` | The three above in one, for pods: `serve`, `worker` or `migrate`, each still a process of its own. See [`deploy/pods/`](../deploy/pods/README.md). |

## How it works

A request, for example `POST /api/v1/todos`:

1. `api/mod.rs` holds every route and the limits around them: request id, body size, time limit, number of requests at
   once. `api/contracts.rs` agrees on the API contract version.
2. `api/auth.rs` takes the one `Authorization` header: `Bearer` (a Silicon Accounts access token for Commit) or `Proof`
   (another app acting for an account).
3. `infrastructure/clients/accounts.rs` checks a token locally against the Accounts public keys, and a proof online.
   `TokenChecker` follows sign-outs and remembers ordinary reads for at most three minutes without the feed.
   All writes, people and board calls check live. For todo, project and board requests with a token,
   `infrastructure/clients/collaboration.rs` asks Silicon Organizations for the caller's teams.
4. `application/` runs the use case. `domain/` holds the values and their rules, without I/O. SQL functions such as
   `commit.todo_access` decide who may see a row, in the same transaction as the change. Lists compute the caller’s circle,
   boards and projects once with `commit.list_access` (migration 0040).
5. `infrastructure/postgres/` writes the change, the saved answer for a retry, the audit record and any notification
   in that one transaction.
6. `worker/outbox.rs` later sends the notification to the Silicon's webhook, and `worker/email.rs` sends mail through
   Postmark. `worker/retention.rs` deletes old rows in small batches.

`POST /webhook/` (`api/webhooks.rs`) receives events from Silicon Accounts: sign-outs, removed access, changed and
deleted accounts. The signature is checked, and each event is applied once.

**Stopping.** On SIGTERM `/readyz` answers 503 at once while the API still takes requests for a few seconds, so that a
load balancer can choose another copy. Then it takes nothing new, finishes what is running, and ends within 25 seconds.
The worker finishes the webhooks and the email it is sending. `/healthz` stays good all the time and asks nobody.

## Run and test

Rust 1.101 and PostgreSQL 18, from the repo's top folder:

```sh
docker compose up -d postgres
cp .env.example .env
cargo run --bin commit-migrate
cargo run --bin commit-api        # http://127.0.0.1:8080/healthz
cargo run --bin commit-worker     # in a second terminal
make check && make test
```

Tests that need PostgreSQL are skipped, and still count as passed, unless `COMMIT_TEST_DATABASE_URL` is set: see
[`tests/`](../tests/README.md). To sign in for real on this machine, use `scripts/dev-accounts.sh`
([`scripts/`](../scripts/README.md)).

## Settings and addresses

`config.rs` reads and checks every setting at start; [`.env.example`](../.env.example) explains them. The main ones:

| Setting | What it does |
| --- | --- |
| `COMMIT_ENVIRONMENT` | `development`, `test` or `production`. Required. Production insists on HTTPS and verified database TLS. |
| `COMMIT_BIND_ADDR`, `SILICON_COMMIT_BACKEND_URL` | Where the API listens, and its public address, without a path. |
| `COMMIT_DATABASE_URL` | The database, for the API and the worker. The API reads `COMMIT_API_DATABASE_URL` first. |
| `COMMIT_DATABASE_MAX_CONNECTIONS` | Connections of one copy, 5 if not set. The worker sends at most two webhooks fewer than that at once. |
| `COMMIT_MIGRATOR_DATABASE_URL`, `COMMIT_SCHEMA_OWNER` | The database as the schema owner, only for `commit-migrate`. |
| `COMMIT_API_DATABASE_ROLE`, `COMMIT_WORKER_DATABASE_ROLE` | Whose rights `commit-migrate` sets after the migrations. Required by `commit-server migrate`. |
| `COMMIT_SHUTDOWN_DELAY_SECONDS`, `COMMIT_SHUTDOWN_TIMEOUT_SECONDS` | How long a stopping API still takes requests (5), and when it ends at the latest (25). |
| `COMMIT_WORKER_BIND_ADDR` | Where the worker answers `/healthz` and `/readyz`. Empty: nowhere. |
| `SILICON_ACCOUNTS_BACKEND_URL` | The Silicon Accounts backend. When it is not ours, the issuer and sign-in page are read from it at start. |
| `SILICON_ACCOUNTS_URL` | The Silicon Accounts pages, only when they are not where its backend says. |
| `SILICON_CONTACTS_BACKEND_URL`, `SILICON_ORGANIZATIONS_BACKEND_URL` | Silicon Contacts and Silicon Organizations. |
| `COMMIT_APP_ID`, `COMMIT_APP_SECRET` | Commit's own sign-in at Silicon Accounts (secret). |
| `COMMIT_ACCOUNTS_WEBHOOK_SECRET` | Checks events from Silicon Accounts (secret). Without it `/webhook/` answers 503. |
| `COMMIT_PROOF_ISSUERS` | Which apps may act for an account, per action. Empty refuses all of them. |
| `COMMIT_POSTMARK_SERVER_TOKEN` | Lets the worker send email (secret). |
| `COMMIT_REPORT_RECIPIENTS` | Who gets bug reports by email, separated by commas (private). Empty: they are only saved, and the log says so. |

Every default address is in [`client/src/endpoints.rs`](../client/src/endpoints.rs), which the CLI and the client share.

## Where data is kept

Everything is in PostgreSQL, in the schema `commit`; helper functions are in `commit_private`. The programs keep nothing
on disk. Attachments are only links: Commit stores no files. Email content waits in `commit.email_jobs`.

## Things that surprise people

- A row someone may not see answers 404, not 403.
- People are stored by their permanent Accounts uuid. `c:` and `si:` ids are only for display and can change.
- A Carbon can manage the work of its Silicons, always under its own name.
- Profile photo links saved before Silicon Accounts moved to its backend address are translated when they are read. The
  saved row stays as it is.
- A webhook can arrive twice. The receiver should skip an `Idempotency-Key` it has already seen.
- Changing a keeping time affects only new rows: each row stores its own end date.
- A new table is closed to the API and the worker until `deploy/postgres_runtime_grants.sql` is extended and run again.
- That file is also part of the program: `migrate` runs it when the two database users are named in its settings.
- `/api/v1/obo/…` are older names of the same routes, with the same sign-in rules.
- A setting name that is no longer read is only a warning in the log at start.
