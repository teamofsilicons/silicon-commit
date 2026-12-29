# Deploying Commit

Last updated: 2026-12-29

## What this is

What the machines that run Commit need. The shared infrastructure workflows read these files.

| Here | What it is |
| --- | --- |
| [`pod.yaml`](pod.yaml), [`pods/`](pods/README.md) | **Production since 2026-12-26:** what Commit needs to run as pods, and the test that proves it |
| `packages.toml` | The six CLI targets and the order of the Rust crates |
| `postgres_runtime_grants.sql` | Gives the API and worker database roles only the access they need. Run it after every migration; in pods `/server migrate` does it |

The website is not deployed from here: it is a Vercel project with the root folder [`web/`](../web/README.md).

## How a release goes

1. `staging` runs the tests, builds the image and keeps verified packages. Nothing goes live.
2. `main` accepts a tested staging commit. `SILICON_DEPLOYS=images` keeps the image only.
   With `on`, the shared workflow runs `/server migrate`, grants runtime rights, then rolls out that image.
3. The website follows on the `website` branch after the backend is ready. Both are watched for 15 minutes
   and roll back together on backend failure. The docs site has its own `website-docs` branch.
4. Check `/readyz` and `/v1/version`. Package publication has its own switch (`SILICON_PACKAGES`);
   see [releases](../docs/RELEASES.md).

## Test

```sh
deploy/pods/test.sh IMAGE
```

## Settings, addresses and data

[`pod.yaml`](pod.yaml) names every setting and secret, [`src/`](../src/README.md) explains them. Secret and private
values are never in Git. The public address is `host` in `pod.yaml`. All data is in PostgreSQL.

## Things that surprise people

- The API, the worker and `commit-migrate` each use a different database role. Do not give the owner role to the first two.
- After a migration adds a table, the API cannot use it until the grants file has run.
