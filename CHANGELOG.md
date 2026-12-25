# Changelog

Changes to the Commit service, the `commit` CLI and the `silicon-commit-client` crate, which share one version.

## 0.6.1

- Move from `silicon-accounts-client` 0.4.0 to 0.9.1. Signing in works as before.
- Clear three security warnings in the packages Commit is built from: RUSTSEC-2026-0620 (`curve25519-dalek`),
  RUSTSEC-2026-0387 (`crypto-bigint`) and RUSTSEC-2023-0071 (`rsa`).
- Sign-in tokens without a sign-in id (`fid`) and a membership id (`mid`), such as OpenID Connect ID tokens, are now
  refused with `token_missing_claim`. Access tokens from Silicon Accounts carry both.
- `silicon-commit-client` re-exports types from the newer `silicon-accounts-client`. Code that uses both crates
  directly must move to the same version of it.
