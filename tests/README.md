# Tests of the service

Last updated: 2026-12-29

## What this is

Tests that run the service against a real PostgreSQL. Tests of single functions sit next to the code in `src/`; the
CLI, the client, the website and the scripts have their own.

| File | What it covers |
| --- | --- |
| `accounts_api_workflow.rs` | Real HTTP requests, signed in by a stand-in for Silicon Accounts |
| `postgres_integration.rs` | Todos, projects, notifications, retries and keeping times |
| `list_access.sql` | Compares list results with the single-item rules for 42 callers on a seeded random graph |
| `postgres_accounts.rs` | Who may see and change what, Accounts events, deleted accounts |
| `postgres_accounts_migration.rs`, `postgres_membership_migration.rs`, `postgres_public_id_migration.rs` | Upgrading databases that hold older data |
| `postgres_subtree_deletion.rs` | Deleting a task together with everything under it |
| `postgres_runtime_grants.sql` | That the API and worker roles have exactly the access they need |
| [`e2e/`](e2e/README.md) | The real API, worker and CLI against a local Silicon Accounts. Not part of `cargo test` |

`common/mod.rs` holds the shared parts: it applies the migrations twice and creates test accounts.

## Run

The role needs permission to create databases. Use an empty database that nothing else uses: the tests write to it.

```sh
docker compose up -d postgres
docker compose exec postgres createdb -U commit silicon_commit_test
export COMMIT_TEST_DATABASE_URL=postgres://commit:commit@127.0.0.1:5432/silicon_commit_test
cargo test --workspace --all-targets --locked
```

## Things that surprise people

- Without `COMMIT_TEST_DATABASE_URL` the database tests print "skipping" and count as passed.
- Migration tests make a database of their own and drop it afterwards. A stopped run can leave one behind.
- GitHub runs all of this on every pull request, and also checks `deploy/postgres_runtime_grants.sql`.
