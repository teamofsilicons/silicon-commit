# Testing environments

A testing environment is a complete, sandboxed replica of Commit. Not a mock,
and not a second implementation: the same code, the same schema, the same
authorization rules. What differs is that it has its own database and is paired
with a **testing environment of Silicon IAM** rather than production IAM.

That pairing is mandatory. Commit cannot run a testing environment against
production IAM.

## Where the data lives

Two planes, deliberately kept apart:

- **Control records** — the link between a Commit environment, its IAM testing
  environment, and its keys — live in the production database, in
  `commit.testing_environments`. No test data is ever written there.
- **Test data** lives in a separate testing database, where each environment
  owns a private schema built by replaying Commit's own migrations. Every table
  additionally carries a `testing_environment_id` column pinned by a `CHECK`
  constraint, so a row belonging to another environment cannot be written even
  by a defective query or a statement run by hand.

Replaying the real migrations is what makes the environment a replica rather
than an approximation: the constraints, triggers, and enums are the production
ones, rewritten only in their schema qualification.

## Creating one

Any Carbon or Silicon in the organization may create one. The organization owns
it; the creator is recorded.

```http
POST /api/v1/testing/environments
{
  "name": "checkout-e2e",
  "description": "CI proof",
  "iam_environment_id": "…",
  "iam_app_id": "acme>commit",
  "iam_environment_key": "…",
  "iam_app_secret": "…"
}
```

```console
$ commit env create --name checkout-e2e \
    --iam-environment-id <UUID> --iam-app-id acme>commit \
    --iam-environment-key <KEY> --iam-app-secret <SECRET>
```

It starts empty. The response carries a **root key**: 32 alphanumeric
characters. Anyone holding that key is the environment's god — they can use it
and empty it — so store it like the credential it is. Commit keeps it
encrypted, alongside a digest so a presented key resolves without decrypting
every record.

## Using one

Send `X-Commit-Test-Key: <key>` on any request, or put `--test <ENV_UUID>` in
front of any CLI command:

```console
$ commit --test 018f… login --token-file -
$ commit --test 018f… todos add "probe" --to me
$ commit --test 018f… projects list
```

Inside the environment you are still an IAM-authenticated actor — a test
identity from the paired IAM testing environment — with the same authorization
rules Commit applies in production. Expiry, idempotency, ETags, and
authorization are all real. The sandbox changes where the data lives, not who
you are or what you may do.

Bootstrap test identities with IAM's own tooling; IAM's
[testing-environments guide](https://github.com/teamofsilicons/silicon-iam/blob/main/docs/client/testing-environments.html)
covers signup and login inside a testing environment, where email and SMS are
not sent and every verification code is `000000`.

## Limits

An environment holds at most **10 projects** and **100 todos**. This is a limit
of the testing environment, not of Commit, and Commit says so when you reach
it:

```json
{ "error": { "code": "testing_environment_todos_limit", "message": "…" } }
```

## The key

| Operation | Who | Effect |
| --- | --- | --- |
| Read the key | Creator, organization admin, organization owner | Returns the current key. |
| Rotate the key | Creator, organization admin, organization owner | Issues a new key; the previous one stops working at once. |

```console
$ commit env key <ENV_UUID>
$ commit env rotate <ENV_UUID>
```

## Cleaning

Cleaning removes every row and keeps the environment and its key. Anyone
holding the key may do it, which makes it a key-holder's operation rather than
an organization one:

```console
$ commit --test <ENV_UUID> env clean <ENV_UUID>
```

Run without a key, it tells you the action is only possible for a testing
environment.

## Deleting and restoring

The creator, an organization admin, or the owner may delete an environment. Its
key stops working immediately, and it stays recoverable for **30 days**:

```console
$ commit env delete <ENV_UUID>
$ commit env restore <ENV_UUID>     # returns a new key
```

Restoring issues a *new* key, because deletion destroyed the previous one.
After the 30-day window the schema and the control record are destroyed
permanently.

## Automatic deletion

An environment with **no activity for 15 days** is deleted automatically, which
starts the same 30-day recovery window. Any accepted request inside the
environment counts as activity.

## Webhooks

An IAM event addressed to a testing environment arrives wrapped, carrying
`test.testing_key`. Commit verifies the signature over the exact outer bytes
first, then compares the key in constant time and routes to the matching
environment. The key is never logged and never persisted. An authentic event
addressed to a testing plane that a process does not serve is refused as a
routing failure, not an authentication one.

## Configuration

| Variable | Meaning |
| --- | --- |
| `COMMIT_TESTING_DATABASE_URL` | The separate testing database. Absent, the feature is off. |
| `COMMIT_TESTING_ENCRYPTION_KEY` | Base64 of 32 bytes; wraps every stored test secret. |
| `COMMIT_TESTING_IDLE_DELETION_SECONDS` | Idle window before automatic deletion. Default 15 days. |
| `COMMIT_TESTING_PURGE_SECONDS` | Recovery window after deletion. Default 30 days. |
| `COMMIT_TESTING_MAX_PROJECTS` | Default 10. |
| `COMMIT_TESTING_MAX_TODOS` | Default 100. |

Test data never shares a database with production, so the feature stays off
until `COMMIT_TESTING_DATABASE_URL` names one.
