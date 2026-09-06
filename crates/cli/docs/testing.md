# Testing environments

A testing environment is a complete, sandboxed replica of Commit: the same
routes, the same rules, the same responses. What differs is that it has its own
database and is paired with a **testing environment of Silicon IAM**, not with
production IAM.

That pairing is required. Commit cannot run a testing environment against
production IAM at all.

## Creating one

Any Carbon or Silicon in the organization can create one; the organization owns
it, and you are recorded as its creator.

    commit env create --name checkout-e2e \
      --iam-environment-id <IAM_ENV_UUID> \
      --iam-app-id acme>commit \
      --iam-environment-key <IAM_ENV_KEY> \
      --iam-app-secret <IAM_APP_SECRET>

It starts empty, and creation returns a 32-character alphanumeric **root key**.
Anyone holding that key is the environment's god: they can use it and empty it.
Store it like the credential it is. The CLI saves it locally so you can start
straight away.

## Using one

Put `--test <ENV_UUID>` in front of any command:

    commit --test 018f… login --token-file -
    commit --test 018f… todos add "probe" --to me
    commit --test 018f… projects list

You are still an IAM-authenticated actor inside the environment — a test
identity from the paired IAM testing environment, with the same authorization
rules Commit applies in production. The sandbox changes where the data lives,
not who you are or what you are allowed to do.

If you have not saved the key, pass it directly:

    commit --test-key <KEY> todos list

## Limits

An environment holds at most **10 projects** and **100 todos**. This is a limit
of the testing environment, not of Commit.

## Managing one

    commit env list
    commit env show <ENV_UUID>
    commit env key <ENV_UUID>          # print the current key
    commit env rotate <ENV_UUID>       # issue a new key; the old one stops working
    commit env use <ENV_UUID> --key <KEY>

The key can be read or rotated by the environment's creator, an organization
admin, or the organization owner.

## Emptying one

Cleaning deletes every row in the environment and keeps the environment itself,
along with its key. Anyone holding the key may do it, so it is a test-only
command:

    commit --test <ENV_UUID> env clean <ENV_UUID>

Running it without `--test` tells you the same thing: this action is only
possible for a testing environment.

## Deleting one

The creator, an organization admin, or the owner may delete an environment. Its
key stops working immediately, and it stays recoverable for 30 days:

    commit env delete <ENV_UUID>
    commit env restore <ENV_UUID>      # returns a new key

Restoring issues a *new* key, because deletion destroyed the old one. After the
30-day window the environment and all its data are gone permanently.

An environment with no activity for 15 days is deleted automatically, which
starts the same 30-day recovery window.
