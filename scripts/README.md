# Scripts

Last updated: 2026-12-26

Tools for people who work on Commit. The service does not use them, and none of them publishes or deploys anything.

| Script | What it does |
| --- | --- |
| `dev-accounts.sh`, `dev-accounts-stop.sh` | Start and stop Commit on this machine against a local Silicon Accounts. Both call `dev_accounts.py`. |
| `e2e-accounts.sh` | Runs the end-to-end scenarios in [`tests/e2e`](../tests/e2e/README.md). |
| `package-apps.sh` | Packs one `commit` program for Silicon Apps. Calls `package_apps.py` and fills in [`packaging/apps.yaml.in`](../packaging/apps.yaml.in). |
| `build-release-macos.sh` | Builds the CLI for release on a Mac. |
| `check_linux_abi.py` | Refuses a Linux program that needs a glibc newer than 2.28. |
| `verify_native_apps_release.py` | Runs a finished archive on its own kind of machine and writes a report. |
| `accounts_uuid128.py` | One-time change of account uuids in the database. A trial run unless told otherwise. Stop every writer first. |

## How a local run works

`dev-accounts.sh` reads the stack file of a running Accounts testkit, migrates its own database, starts `commit-api` on
`127.0.0.1:4141` and `commit-worker`, and points Commit's webhook at the local Accounts to that API.

```sh
COMMIT_TEST_STACK=/path/to/test-stack.json scripts/dev-accounts.sh --build
python3 scripts/dev_accounts.py status      # what is running, without secrets
python3 scripts/dev_accounts.py env         # settings that point the CLI here
scripts/dev-accounts-stop.sh
```

## Test

No network and no database are needed:

```sh
for t in scripts/test_*.py; do python3 "$t"; done
```

## Settings, addresses and data

`python3 scripts/dev_accounts.py --help` lists the settings. The local database is `commit_e2e` on `127.0.0.1:5460`
(change it with `COMMIT_DEV_DATABASE_URL`). Packed archives go to `dist/apps/`. Git ignores both `dist/` and `.mig/`.

## Things that surprise people

- Packing needs `silicon-apps` 0.2 on `PATH`, or `SILICON_APPS` set to its path.
- `dev-accounts-stop.sh` puts the webhook address at the local Accounts back; `--keep-webhook` leaves it.
- GitHub's `release` workflow builds and packs all six kinds of machine. A Carbon uploads them:
  [releases](../docs/RELEASES.md).
