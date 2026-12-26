# Changelog

Changes to the Commit service, the `commit` CLI and the `silicon-commit-client` crate, which share one version.

## Unreleased

The backend moves to `https://backend.commit.teamofsilicons.com`; `commit.teamofsilicons.com` serves pages only, and
`api.commit.teamofsilicons.com` stops. No old name is kept, so this needs a new minor version.

- Settings are now `SILICON_COMMIT_BACKEND_URL`, `SILICON_ACCOUNTS_BACKEND_URL`, `SILICON_ACCOUNTS_URL`,
  `SILICON_CONTACTS_BACKEND_URL` and `SILICON_ORGANIZATIONS_BACKEND_URL`. The older names are no longer read.
- CLI: `--backend-url` and `--accounts-backend-url` replace `--api-url` and `--accounts-url`, and
  `commit config backend-url` and `commit config accounts-backend-url` save them. Everybody signs in again once.
- `silicon-commit-client`: every address is a constant in `endpoints`.
- Accounts' webhook for Commit must be registered again as `https://backend.commit.teamofsilicons.com/webhook/`.
- Move from `silicon-accounts-client` 0.9.1 to 0.10.0, for now from its repository. Code that uses both crates directly
  must move to the same version of it. Commit's crates cannot be published before that version is on crates.io.

`POST /v1/people/resolve` reads up to 100 people by ID or UUID in one call. The website uses it for the names on a page.

The backend is ready to run as pods, with more than one copy (`deploy/pods/`). For whoever runs it:

- New program `commit-server` with `serve`, `worker` and `migrate`. The three separate programs stay.
- `commit-migrate` can give the API's and the worker's database users their rights itself: name them in
  `COMMIT_API_DATABASE_ROLE` and `COMMIT_WORKER_DATABASE_ROLE`.
- Stopping: `/readyz` answers 503 at once, and the API still takes requests for 5 seconds
  (`COMMIT_SHUTDOWN_DELAY_SECONDS`). Everything ends within 25 seconds, before 30.
- One copy uses at most 5 database connections, before 16 (`COMMIT_DATABASE_MAX_CONNECTIONS`), and the worker sends 2
  webhooks at once, before 16 (`COMMIT_WORKER_DELIVERY_CONCURRENCY`).
- The worker no longer asks the database every second. Migration 0039 lets the database wake it for a new webhook or
  email; it also looks when a retry is due, and at least every 30 seconds. Run the grants file after this migration.
- The worker can answer `/healthz` and `/readyz` (`COMMIT_WORKER_BIND_ADDR`), and `COMMIT_DATABASE_CA_PEM` holds the
  certificates that signed the database's certificate.

## 0.6.1

- Move from `silicon-accounts-client` 0.4.0 to 0.9.1. Signing in works as before.
- Clear three security warnings in the packages Commit is built from: RUSTSEC-2026-0620 (`curve25519-dalek`),
  RUSTSEC-2026-0387 (`crypto-bigint`) and RUSTSEC-2023-0071 (`rsa`).
- Sign-in tokens without a sign-in id (`fid`) and a membership id (`mid`), such as OpenID Connect ID tokens, are now
  refused with `token_missing_claim`. Access tokens from Silicon Accounts carry both.
- `silicon-commit-client` re-exports types from the newer `silicon-accounts-client`. Code that uses both crates
  directly must move to the same version of it.
