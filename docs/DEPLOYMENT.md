# Deployment

The staging workflow tests the image without putting it live. When `SILICON_DEPLOYS=on`, promoting a
verified staging commit to `main` runs `/server migrate`, rolls out that same image and then moves the
website. With `images`, it only stores images. See [releases](RELEASES.md) for the separate packages switch.

Migration 0040 adds indexes and list functions. It leaves the old checks, contract ledger and grants in place.
To roll back the service, run the previous API and worker on the upgraded database. Keep the new migration
ledger; do not run an older migrator against it. Check readiness, read a known todo and confirm pending
notifications drain. Keep a recoverable backup before upgrading.

The pod migrator sets grants as part of the job. For a separate local installation, use these steps:

Run `commit-migrate` once with `COMMIT_MIGRATOR_DATABASE_URL` and `COMMIT_SCHEMA_OWNER` set to the schema owner. Run
the API and worker with separate runtime roles. Grant them the application privileges after every schema migration:

```sh
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 \
  -v database_name=silicon_commit -v schema_owner=commit_migrator \
  -v api_role=commit_api -v worker_role=commit_worker \
  -f deploy/postgres_runtime_grants.sql
```

Use the reviewed role template; do not grant blanket table deletion or routine execution.
`tests/postgres_runtime_grants.sql` checks the result.

The API needs `COMMIT_APP_SECRET`, `COMMIT_ACCOUNTS_WEBHOOK_SECRET` and, for apps that act for accounts,
`COMMIT_PROOF_ISSUERS` ([Silicon Accounts integration](ACCOUNTS.md)). `COMMIT_REPORT_RECIPIENTS` says who gets bug
reports by email. Without it, reports are saved with `queued: false`. Check `/health` or `/healthz` for liveness
and `/readyz` for readiness; the product API is mounted at `/v1/`,
and Silicon Accounts events arrive at `/webhook/`.

For remaining unlinked IAM rows see [`commit-migrate link-identities`](ACCOUNTS.md).

Commit's own production runs as pods. [`deploy/`](../deploy/README.md) says what they need and how a release goes.
