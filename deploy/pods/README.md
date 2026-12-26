# Commit as pods

Last updated: 2026-12-26

## What this is

Everything that Commit's backend needs to run as pods, where more than one copy runs at the same time. Nothing here is
live yet; today's server is described in [`../shared-host/`](../shared-host/README.md).

| Here | What it is |
| --- | --- |
| [`../pod.yaml`](../pod.yaml) | What the infrastructure has to give Commit: commands, settings, secrets, database users, size |
| [`../../Dockerfile`](../../Dockerfile) | The image. It holds one program, `/server`, and nothing else |
| `two-copies.sh` | Proves that two copies work together |
| `every-call.sh` | Makes every API call at least once, stops and crashes in the middle of work, and runs on a copied database |
| `measure.sh` | Memory, processor time and database statements of one copy with nothing to do, and what two typical things of a page cost |
| `test.sh` | Runs the first two of these after each other. GitHub calls only this |
| `test/` | Only for these tests: a stand-in for our other services and Postmark, and the checks. Never part of the image |

## How it works

The same image runs three commands, each with its own database user:

| Command | What it does | Database user |
| --- | --- | --- |
| `/server migrate` | Once before every update: changes the tables, then sets what the two users below may do | `commit`, the owner |
| `/server serve` | Answers requests on port 8080 | `commit_api` |
| `/server worker` | Sends webhooks and emails, deletes old data. Port 8080 only has `/healthz` and `/readyz` | `commit_worker` |

The rules for both users are in [`../postgres_runtime_grants.sql`](../postgres_runtime_grants.sql), which is part of the
program. `migrate` applies them every time, also when there is nothing to change, and fails if it can't.

## Run two copies on your own computer

You need Docker and nothing else:

```sh
docker build --build-arg GIT_COMMIT_SHA="$(git rev-parse HEAD)" -t commit-pods-image .
deploy/pods/test.sh commit-pods-image
```

`two-copies.sh` starts a database, `migrate`, two API copies and two workers with a read-only disk, and checks them:

1. What copy 1 saves, copy 2 reads at once. The same for sign-in, and for a sign-out that Silicon Accounts reports.
2. Live connections are left out: Commit has none.
3. Two workers send every webhook and email once, also when one of them is stopped in the middle.
4. Copy 1 is stopped in the middle of requests, and none of them fails.
5. All copies start again with nothing kept, and everything is still there.

`every-call.sh` starts the same things and then makes every call that [`openapi.yaml`](../../openapi.yaml) lists: the
normal case, without a sign-in, with somebody else's sign-in and with wrong input. A call without a case, or one that
the router has and `openapi.yaml` does not, makes it fail. Its cases are in `test/every_call.py`. Then:

- Everything stops in the middle of work, and one copy starts again with nothing kept. It must give the same answers as
  before. A request that was running is answered, and every waiting webhook and email is sent once.
- It builds a database of today's version (0038, from the migration files) with another owner, fills it with everything
  from above, and copies it into an empty one without owners and rights. `migrate` runs on the copy twice. Afterwards
  every row must be the same, both database users must have exactly their rights, and one copy must run on it.
- That copy crashes in the middle of work, and starts again with nothing kept. Nothing is lost. What was being sent at
  that moment is sent a second time, with the same key.

Each script takes the image as its first argument and also runs alone. All containers start with `commit-pods-`, no port
is opened, and everything is removed at the end, except the image.

## Settings

[`../pod.yaml`](../pod.yaml) names what a pod gets, [`.env.example`](../../.env.example) explains every setting. The test
starts each program with exactly the names in `pod.yaml`, so a missing one shows up there.

## Things that surprise people

- Every database address must end in `?sslmode=verify-full&sslrootcert=/certificates/rds.pem`. That file holds Amazon's
  certificates and is in every pod, because no computer knows the authority of RDS by itself.
- `migrate` must sign in as the owner of the database, and everything in the schema `commit` must belong to that user.
  So restore a copied database as `commit`.
- A worker that is killed, not stopped, may send what it was sending a second time. Webhooks carry the same
  `Idempotency-Key` then. An email may arrive twice.
- A webhook that waits for a slow receiver holds one database connection. That is why the worker sends at most three
  fewer at once than it has connections. Of those three, one waits for the database to announce new work.
- Old data is first looked for one hour after a worker started.
- Without `COMMIT_POSTMARK_SERVER_TOKEN` the worker runs, but every waiting email is given up after 12 tries, one every 5
  minutes. The log says so at the start.
- As soon as a worker runs, it sends everything that waits in its database, to real Silicons and real people. A copy of
  real data for practice must have no worker, or one without the token and without a way to the internet.
