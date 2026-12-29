# Scripts

Last updated: 2026-12-29

Tools for people who work on Commit. The service does not use them, and none of them publishes or deploys anything.

| Script | What it does |
| --- | --- |
| `dev-accounts.sh`, `dev-accounts-stop.sh` | Start and stop Commit on this machine against a local Silicon Accounts. Both call `dev_accounts.py`. |
| `e2e-accounts.sh` | Runs the end-to-end scenarios in [`tests/e2e`](../tests/e2e/README.md). |
| `package-apps.sh` | Packs one `commit` program for Silicon Apps. Calls `package_apps.py` and fills in [`packaging/apps.yaml.in`](../packaging/apps.yaml.in). |
| `build-release-macos.sh` | Builds the CLI for release on a Mac. |
| `check_linux_abi.py` | Refuses a Linux program that needs a glibc newer than 2.28. |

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
- GitHub's `release` workflow builds and packs all six kinds of machine. The staging workflow keeps them for main:
  [releases](../docs/RELEASES.md).

For the browser tests, CI points `SILICON_ORGANIZATIONS_BACKEND_URL` and `SILICON_CONTACTS_BACKEND_URL`
at a loopback stand-in. The development script only accepts local overrides.

## Local proof scopes

The development stack lets its test interface use these actions by default. Production requires its own explicit grants.

```text
commit.todos.list commit.todos.create commit.todos.read commit.todos.update commit.todos.delete
commit.todo_notes.list commit.todo_notes.create commit.projects.list commit.projects.read commit.projects.update
commit.project_tasks.list commit.project_tasks.create commit.project_tasks.update commit.project_tasks.claim
```
