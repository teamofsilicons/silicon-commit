//! Everything of the Silicon Commit backend in one program, for a container image.
//!
//! ```text
//! commit-server serve      answer HTTP requests (as commit-api)
//! commit-server worker     send webhooks and emails, delete old data (as commit-worker)
//! commit-server migrate    apply the schema migrations and set the rights of the two database
//!                          users above, then exit (as commit-migrate)
//! ```
//!
//! Each command is a process of its own with its own settings and database role: `serve` and
//! `worker` never read the schema owner's address.

use std::process::ExitCode;

use anyhow::{bail, ensure};
use silicon_commit::{
    api,
    config::{MigrationSettings, Settings},
    infrastructure::postgres,
    logging, worker,
};

const USAGE: &str = "usage: commit-server serve | worker | migrate";

#[tokio::main]
async fn main() -> ExitCode {
    let _ = dotenvy::dotenv();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // One JSON line like every other, also when a wrong setting stopped it before logging began.
            eprintln!(
                "{}",
                serde_json::json!({
                    "level": "ERROR",
                    "target": "commit_server",
                    "fields": { "message": "stopped with an error", "error": format!("{error:#}") },
                })
            );
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let [command] = arguments.as_slice() else {
        bail!("{USAGE}");
    };
    match command.as_str() {
        "serve" => {
            let settings = Settings::from_env_for_api()?;
            logging::init(&settings.log_filter)?;
            api::serve(settings).await
        }
        "worker" => {
            let settings = Settings::from_env_for_worker()?;
            logging::init(&settings.log_filter)?;
            worker::run(settings).await
        }
        "migrate" => {
            let settings = MigrationSettings::from_env()?;
            logging::init(&settings.log_filter)?;
            // Nobody runs the grants file by hand here, and without it neither user can read a table.
            ensure!(
                settings.runtime_roles.is_some(),
                "COMMIT_API_DATABASE_ROLE and COMMIT_WORKER_DATABASE_ROLE are required"
            );
            postgres::migrate_once(&settings).await
        }
        other => bail!("unknown command `{other}`. {USAGE}"),
    }
}
