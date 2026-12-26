# Commit on the shared host

Last updated: 2026-12-26

Since 2026-12-25 production Commit runs on `silicon-small-apps`, an EC2 machine in `us-east-1` that it shares with
other Silicon products. It runs as two systemd services instead of the Docker containers in
[`deploy/aws`](../aws/README.md). Look up `backend.commit.teamofsilicons.com` for the current address.

These files are Commit's part of that machine, copied from the commands that set it up on 2026-12-25, as recorded by
AWS Systems Manager. They were not read back from the machine, and nothing here installs them.

**Not live yet:** the `Caddyfile` is the state after the address change of 2026-12-26 (pages on Vercel, only the backend
here). Until it is installed, the machine serves the API at `api.commit`, answers 410 at `backend.commit`, and serves the
documentation at `docs.commit`. [Changing the addresses](#changing-the-addresses) has the steps.

| File here | On the machine |
| --- | --- |
| `commit-api.service`, `commit-worker.service` | `/etc/systemd/system/` |
| `Caddyfile` | Commit's part of `/etc/caddy/Caddyfile`, which also holds other products' sites |

Also on the machine, and not in Git:

- `/opt/commit/bin/`: the `commit-api` and `commit-worker` programs, run as the system user `commit`.
- `/opt/commit/docs/`: the built documentation site, until it moves to Vercel.
- `/etc/commit/api.env` and `/etc/commit/worker.env`: settings and secrets, readable by root only. Never commit them.
  `COMMIT_BIND_ADDR` is `127.0.0.1:8130`.

## Changing the addresses

Only after `backend.accounts`, `backend.contacts` and `backend.organizations` answer, because this version calls them:

1. In `/etc/commit/api.env` set `SILICON_COMMIT_BACKEND_URL=https://backend.commit.teamofsilicons.com` and remove
   `COMMIT_PUBLIC_BASE_URL`, `ACCOUNTS_URL`, `ACCOUNTS_API_URL`, `COMMIT_CONTACTS_URL` and `COMMIT_ORGANIZATIONS_URL`.
   The hosted Silicon Accounts, Contacts and Organizations are the defaults.
2. Install the new `commit-api` and `commit-worker`, and replace Commit's three sites in `/etc/caddy/Caddyfile` with the
   one here. The documentation must be on Vercel by then (`docs-site/vercel.json`).
3. Set Commit's webhook at Silicon Accounts to `https://backend.commit.teamofsilicons.com/webhook/`.
4. Run `move-saved-links.sql` once as the schema owner: Commit's saved profile photo links follow Silicon Accounts.
5. Deploy the website, and release the CLI and the Rust client.

Release steps for this machine: [`RELEASE.md`](RELEASE.md). `deploy/aws/bootstrap.py`, `deploy/aws/host.py` and
`deploy/aws/deploy_docs.py` target the previous one.
