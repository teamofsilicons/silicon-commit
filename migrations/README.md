# Database migrations

Last updated: 2026-12-29

## What this is

The PostgreSQL schema of Commit, as numbered SQL files that run in order. `commit-migrate` contains all of them and
applies the missing ones. The API and the worker never change the schema.

## How it works

1. `commit-migrate` connects with `COMMIT_MIGRATOR_DATABASE_URL` and stops unless that role is `COMMIT_SCHEMA_OWNER`
   and owns every Commit object ([`src/infrastructure/postgres/mod.rs`](../src/infrastructure/postgres/mod.rs)).
2. SQLx runs the files that `public._sqlx_migrations` does not list yet, and checks that the earlier ones are unchanged.
3. An administrator then runs [`deploy/postgres_runtime_grants.sql`](../deploy/postgres_runtime_grants.sql), which gives
   the API and the worker only the access they need.

| Files | What they add |
| --- | --- |
| 0001 to 0004 | Accounts, todos, projects; saved answers for retries, the audit record and the notification queue |
| 0005 to 0015 | Closed default access, keeping times, attachments, notification settings |
| 0016 to 0032 | The earlier sign-in system and its testing environments, project members and versions, email |
| 0033 to 0036 | The move to Silicon Accounts: every row belongs to an account uuid |
| 0037, 0038 | Teams, categories and boards |
| 0039 | Waking the worker when there is something to send |
| 0040 | List access functions and indexes for board owners and members |

## Run and test

```sh
cargo run --bin commit-migrate
COMMIT_TEST_DATABASE_URL=postgres://… cargo test --test postgres_accounts_migration
```

## Adding one

Create `NNNN_short_name.sql` with the next number. Add its tables to `deploy/postgres_runtime_grants.sql` and to the
check in `tests/postgres_runtime_grants.sql`.

## Things that surprise people

- Never edit a file that has run anywhere: SQLx compares checksums and refuses to continue.
- There is no way back. Before a release, have a backup you can restore.
- After 0033 has started, programs from before it cannot write to the database any more.
- Many rules live here and not in Rust: who may see a row, which rows can never change, and what the worker may delete.
- Tables of the earlier sign-in system still exist for their history. The current service does not sign anyone in with them.
