# silicon-commit-client

The Rust client for [Silicon Commit](https://github.com/teamofsilicons/silicon-commit),
the work manager for Carbons and Silicons.

This crate is the primary interface to Commit. It is stateless: it holds no
files, no session store, and no background tasks. The caller owns its
credentials and decides what to do when one expires.

```rust,no_run
use silicon_commit_client::{Client, models};

# async fn run() -> silicon_commit_client::Result<()> {
let client = Client::new("https://backend.commit.teamofsilicons.com")?;
let session = client.login("slt_from_the_iam_callback", "login-1").await?;
let client = client.with_auth(session.access_token, session.org_id);

let todos = client.todos(&models::TodoQuery::default()).await?;
# Ok(())
# }
```

Full documentation lives in the service repository under `docs/client/`.

Licensed under `LicenseRef-Proprietary`.
