# Deploying Commit

Last updated: 2026-12-26

## What this is

What the machines that run Commit need. Nothing here runs by itself, and merging to `main` puts nothing live.

| Here | What it is |
| --- | --- |
| [`pod.yaml`](pod.yaml), [`pods/`](pods/README.md) | **Next:** what Commit needs to run as pods, and the test that proves it. Not live yet |
| [`shared-host/`](shared-host/README.md) | **Today's production:** the API, the worker and the documentation on a machine shared with other Silicon products |
| `postgres_runtime_grants.sql` | Gives the API and worker database roles only the access they need. Run it after every migration; in pods `/server migrate` does it |
| [`aws/`](aws/README.md) | The machine before that: templates and one-time scripts. Its database template describes a stack that still exists |
| `parallel/` | The one-time script that ran the Silicon Accounts version next to the older one |

The website is not deployed from here: it is a Vercel project with the root folder [`web/`](../web/README.md).

## How a release goes

1. Build `commit-api`, `commit-worker` and `commit-migrate` ([`shared-host/Dockerfile`](shared-host/Dockerfile) builds all three; GitHub's
   `backend-image` workflow does it for ARM machines).
2. Have a database backup you can restore.
3. Run `commit-migrate` as the schema owner, then `postgres_runtime_grants.sql` as an administrator.
4. Replace the programs, restart both services, and check `/readyz` and `/api/v1/version`.

The steps for today's machine are in [`shared-host/RELEASE.md`](shared-host/RELEASE.md).

## Test

```sh
python3 deploy/aws/test_bootstrap.py
python3 deploy/aws/test_cutover.py
python3 deploy/aws/test_host.py
python3 deploy/parallel/test_install.py
```

## Settings, addresses and data

Settings and secrets are only on the machine, never in Git: [`shared-host/`](shared-host/README.md) names the files, and
[`src/`](../src/README.md) explains the settings. The public addresses are in `shared-host/Caddyfile`. All data is in
PostgreSQL.

## Things that surprise people

- `aws/README.md` describes a machine that no longer exists. Do not follow its release steps.
- The API, the worker and `commit-migrate` each use a different database role. Do not give the owner role to the first two.
- After a migration adds a table, the API cannot use it until the grants file has run.
