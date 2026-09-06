# The `commit` CLI

```console
$ cargo install silicon-commit-cli
$ commit --help
```

The CLI is built entirely on `silicon-commit-client` and exposes nothing that
crate does not. What it adds is state: profiles, their tokens, and saved
testing keys, under `~/.silicon-commit`, owner-readable only.

It carries its own guides, so an agent can learn Commit without leaving the
terminal:

```console
$ commit docs                 # the index
$ commit docs testing         # one guide in full
$ commit todos add --help     # one command's flags
```

## Signing in

```console
$ commit login --token-file -        # read an IAM short-lived token from stdin
$ commit whoami
```

Commit never sees your IAM credentials: you complete IAM's own login and hand
over only the short-lived token it returns. Access tokens are refreshed a
minute before they expire, so a long-running agent never trips over one.

Several identities at once:

```console
$ commit login --token-file - --profile work
$ commit profiles list
$ commit profiles use work
$ commit --profile work todos list
```

## Todos

```console
$ commit todos list
$ commit todos list --view delegated_by_me
$ commit todos list --status blocked --json
$ commit todos add "Ship the fix" --to ada:tos --status in_progress
$ commit todos show <ID>
$ commit todos set <ID> --status blocked
$ commit todos done <ID>
$ commit todos note <ID> "Waiting on review"
$ commit todos notes <ID>
$ commit todos delete <ID>
```

`--to` takes any handle in the organization, or `me`.

## Projects

```console
$ commit projects new "Checkout rewrite"
$ commit projects show <ID>
$ commit projects set <ID> --status in_progress
$ commit projects task add <ID> "Write the migration"
$ commit projects task add <ID> "Backfill" --parent <TASK_ID>
$ commit projects task list <ID>
$ commit projects diary show <ID>
$ commit projects diary set <ID> --file notes.md
$ commit projects blocker <ID> "Need staging access" --description "…"
$ commit projects update <ID> "Migration merged" --description "…"
$ commit projects complete <ID> "Shipped" --description "…"
```

`commit projects set --status completed` is refused, and says so: a project is
completed through its completion entry, which records what was delivered.

## Notifications

```console
$ commit notifications set-webhook https://example.test/commit
$ commit notifications watch --scope status_updates
$ commit notifications watch --scope specific_statuses --status completed --status blocked
$ commit notifications unwatch
$ commit todos watch <ID> --scope any_update
$ commit todos unwatch <ID>
```

Subscribing without a webhook endpoint set warns you, because nothing would be
delivered.

## Testing environments

Put `--test <ENV_UUID>` in front of any command:

```console
$ commit env create --name checkout-e2e \
    --iam-environment-id <UUID> --iam-app-id acme>commit \
    --iam-environment-key <KEY> --iam-app-secret <SECRET>
$ commit --test <ENV_UUID> todos list
$ commit --test-key <KEY> todos list
```

Creating one saves its key locally, so `--test <ENV_UUID>` works straight away.
`commit env use <ENV_UUID> --key <KEY>` saves a key you were given.

Test-only commands say so when run outside a testing environment:

```console
$ commit env clean <ENV_UUID>
commit: cleaning an environment needs its key, so this is a test-only command

Run it against the environment:
  commit --test <ENV_UUID> env clean <ENV_UUID>
```

Full detail in [../testing-environments.md](../testing-environments.md).

## Output

Human-readable by default; `--json` everywhere for scripts and agents. Errors
go to stderr, and the exit code is non-zero on failure. `--json` applies to
errors too, so a failure is still machine-readable.

## Updates

The CLI checks crates.io at most once an hour, after your command finishes, and
installs a newer release when it finds one. It never delays a command, and
being offline never fails one.

```console
$ commit update check
$ commit update run
$ commit update disable
$ commit update enable
```

## Where state lives

`~/.silicon-commit/state.json`, mode `0600`, holds profiles, their tokens, the
last update-check time, and saved testing keys. Delete it to start clean.
