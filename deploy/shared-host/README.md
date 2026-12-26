# Commit on the shared host

Last updated: 2026-12-26

Since 2026-12-25 production Commit runs on `silicon-small-apps`, an EC2 machine in `us-east-1` that it shares with
other Silicon products. It runs as two systemd services instead of the Docker containers in
[`deploy/aws`](../aws/README.md). Look up `api.commit.teamofsilicons.com` for the current address.

These files are Commit's part of that machine, copied from the commands that set it up on 2026-12-25, as recorded by
AWS Systems Manager. They were not read back from the machine, and nothing here installs them.

| File here | On the machine |
| --- | --- |
| `commit-api.service`, `commit-worker.service` | `/etc/systemd/system/` |
| `Caddyfile` | Commit's three sites in `/etc/caddy/Caddyfile`, which also holds other products' sites |

Also on the machine, and not in Git:

- `/opt/commit/bin/`: the `commit-api` and `commit-worker` programs, run as the system user `commit`.
- `/opt/commit/docs/`: the built documentation site.
- `/etc/commit/api.env` and `/etc/commit/worker.env`: settings and secrets, readable by root only. Never commit them.
  `COMMIT_BIND_ADDR` is `127.0.0.1:8130`.

Release steps for this machine: [`RELEASE.md`](RELEASE.md). `deploy/aws/bootstrap.py`, `deploy/aws/host.py` and
`deploy/aws/deploy_docs.py` target the previous one.
