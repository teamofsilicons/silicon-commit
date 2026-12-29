# Deploying Commit

Last updated: 2026-12-27

## What this is

What the machines that run Commit need. Nothing here runs by itself, and merging to `main` puts nothing live.

| Here | What it is |
| --- | --- |
| [`pod.yaml`](pod.yaml), [`pods/`](pods/README.md) | **Production since 2026-12-26:** what Commit needs to run as pods, and the test that proves it |
| [`shared-host/`](shared-host/README.md) | The machine before that, switched off on 2026-12-26. Its `Dockerfile` is still built by the checks on GitHub |
| `postgres_runtime_grants.sql` | Gives the API and worker database roles only the access they need. Run it after every migration; in pods `/server migrate` does it |
| `parallel/` | The one-time script that ran the Silicon Accounts version next to the older one |

The website is not deployed from here: it is a Vercel project with the root folder [`web/`](../web/README.md).

## How a release goes

1. A merge into `main` builds the image and runs all backend tests with it. That puts nothing live.
2. Whoever looks after [silicon-infrastructure](https://github.com/teamofsilicons/silicon-infrastructure) releases that
   image. `/server migrate` runs first: it changes the tables and sets the rights of both database users.
3. Check `/readyz` and `/api/v1/version`.

## Test

```sh
python3 deploy/parallel/test_install.py
```

## Settings, addresses and data

[`pod.yaml`](pod.yaml) names every setting and secret, [`src/`](../src/README.md) explains them. Secret and private
values are never in Git. The public address is `host` in `pod.yaml`. All data is in PostgreSQL.

## Things that surprise people

- The API, the worker and `commit-migrate` each use a different database role. Do not give the owner role to the first two.
- After a migration adds a table, the API cannot use it until the grants file has run.
