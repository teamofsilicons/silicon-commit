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

## 0.6.1

- Move from `silicon-accounts-client` 0.4.0 to 0.9.1. Signing in works as before.
- Clear three security warnings in the packages Commit is built from: RUSTSEC-2026-0620 (`curve25519-dalek`),
  RUSTSEC-2026-0387 (`crypto-bigint`) and RUSTSEC-2023-0071 (`rsa`).
- Sign-in tokens without a sign-in id (`fid`) and a membership id (`mid`), such as OpenID Connect ID tokens, are now
  refused with `token_missing_claim`. Access tokens from Silicon Accounts carry both.
- `silicon-commit-client` re-exports types from the newer `silicon-accounts-client`. Code that uses both crates
  directly must move to the same version of it.
