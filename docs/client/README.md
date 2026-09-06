# The Rust client

`silicon-commit-client` is the primary interface to Commit. Everything a caller
can do over HTTP has a method on it, and nothing internal to Commit — the
outbox worker, the IAM event receiver, schema provisioning — is reachable
through it.

```toml
[dependencies]
silicon-commit-client = "0.1"
```

## It is stateless, and that is deliberate

The client holds no files, no session store, and no background tasks. An
expired token produces an error; deciding what to do about it — refresh,
re-authenticate, give up — stays with you, because only you know where your
credentials live and who may be prompted for new ones.

The `commit` CLI is one such caller: it stores tokens under
`~/.silicon-commit` and refreshes them, using nothing but this crate.

## Connecting

```rust,no_run
use silicon_commit_client::{Client, models};

# async fn run() -> silicon_commit_client::Result<()> {
let client = Client::new("https://backend.commit.teamofsilicons.com")?;
# Ok(())
# }
```

`Client::new` accepts an origin or a full `/api/v1` base. Plain HTTP is
accepted only for loopback hosts, so a mistyped production URL cannot quietly
send tokens in the clear.

## Signing in

Commit never receives an actor's IAM credentials. Complete IAM's own login,
then hand the resulting short-lived token to `login`:

```rust,no_run
# use silicon_commit_client::Client;
# async fn run(client: Client) -> silicon_commit_client::Result<()> {
let session = client.login("slt_from_the_iam_callback", "login-1").await?;
let client = client.with_auth(session.access_token, session.org_id);
# Ok(())
# }
```

`refresh` rotates a session and `logout` revokes one. A refresh token ends the
whole family; an access token ends only itself.

## Idempotency keys

Every mutating method takes a key as its last argument. Commit binds it to the
caller, route, and body, and replays the original response for a repeat of the
same request:

- Retrying? Pass the **same** key.
- New operation? Pass a **new** key.

A UUID per logical operation, held across retries, is the usual shape.

## Working with todos

```rust,no_run
# use silicon_commit_client::{Client, models};
# async fn run(client: Client) -> silicon_commit_client::Result<()> {
let page = client.todos(&models::TodoQuery {
    view: models::TodoView::DelegatedByMe,
    status: Some(models::TodoStatus::Blocked),
    ..models::TodoQuery::default()
}).await?;

let created = client.create_todo(&models::TodoCreate {
    title: "Ship the fix".to_owned(),
    assigned_to: "ada:tos".to_owned(),
    status: models::TodoStatus::InProgress,
    ..models::TodoCreate::default()
}, "todo-create-1").await?;

client.update_todo(
    created.id,
    &models::TodoPatch {
        status: Some(models::TodoStatus::Completed),
        ..models::TodoPatch::default()
    },
    "todo-done-1",
).await?;
# Ok(())
# }
```

`TodoPatch` leaves omitted fields alone. `TodoPatch::clear_description()`
removes a description, as opposed to leaving it unchanged.

Pagination is by opaque cursor: when a page returns `next_cursor`, pass it back
as `TodoQuery::cursor`.

## Working with projects

`projects`, `create_project`, `project`, `update_project`, `diary`, `set_diary`,
`project_tasks`, `create_project_task`, `update_project_task`,
`create_blocker`, `create_update`, and `complete_project` cover the whole
surface. `complete_project` is the only route to `completed`.

`set_diary` and `set_notification_settings` take the version you last read.
Commit refuses the write if somebody else has changed it meanwhile.

## Errors

```rust,no_run
# use silicon_commit_client::{Client, Error, models};
# async fn run(client: Client) -> anyhow::Result<()> {
match client.todo(uuid::Uuid::nil()).await {
    Ok(todo) => println!("{}", todo.title),
    Err(error) if error.not_found() => println!("no such todo"),
    Err(error) if error.retryable() => println!("retry with the same idempotency key"),
    Err(error) => return Err(error.into()),
}
# Ok(())
# }
```

`Error::Api` keeps the full response body, so per-field validation detail
survives. `code()` is the stable machine-readable reason; branch on it rather
than on the message.

## Testing environments

```rust,no_run
# use silicon_commit_client::Client;
# async fn run(client: Client) -> silicon_commit_client::Result<()> {
let sandbox = client.with_test_key("A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6")?;
# Ok(())
# }
```

Every method on `sandbox` runs inside that environment, using the same routes
and bodies as production — which is the point of testing against one. See
[../testing-environments.md](../testing-environments.md).

## Staying current

On a completed request, at most once an hour, the client checks crates.io for a
newer stable release. A compiled library cannot replace running code, so an
update advances your project's `Cargo.lock`; the next build picks it up.

```rust,no_run
# use silicon_commit_client::{Client, UpdatePolicy};
# fn run() -> silicon_commit_client::Result<()> {
let client = Client::new("https://backend.commit.teamofsilicons.com")?
    .auto_update(UpdatePolicy::Disabled);
# Ok(())
# }
```

`SILICON_COMMIT_CLIENT_AUTO_UPDATE=false` does the same without a code change,
and `Client::update_status()` reports what happened. The check runs after the
response is in hand, so it cannot delay or fail your request; an offline
registry, a missing manifest, or a refused Cargo command are all recorded and
ignored.

## What `Debug` will not print

`Client`'s `Debug` shows the base URL, the organization, and whether it is
authenticated or pointed at a testing environment. It never prints the bearer
token or the testing key, because `Debug` output ends up in logs.
