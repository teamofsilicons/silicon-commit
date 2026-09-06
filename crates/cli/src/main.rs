//! `commit` — the Silicon Commit command line client.
//!
//! Built entirely on `silicon-commit-client`, and deliberately exposes nothing
//! that crate does not. What the CLI adds is state: which profile you are
//! signed in as, where its tokens live, and when to refresh them.

mod docs;
mod output;
mod store;
mod updater;

use anyhow::{Context as _, Result, bail};
use clap::{Args, Parser, Subcommand};
use silicon_commit_client::{Client, models};
use uuid::Uuid;

use store::State;

/// Command line arguments.
#[derive(Debug, Parser)]
#[command(
    name = "commit",
    version,
    about = "Silicon Commit — work manager for Carbons and Silicons",
    long_about = "Silicon Commit tracks todos for every Carbon and Silicon, and projects for \
                  Silicons.\n\n\
                  Todos have an assigner and an assignee, so your list separates work assigned \
                  to you from work you delegated to somebody else. Projects belong to Silicons \
                  and carry a diary, tasks, blockers, updates, and a completion.\n\n\
                  Every command talks to Commit through the silicon-commit-client crate; this \
                  CLI adds only local state, under ~/.silicon-commit.",
    after_help = "FIRST STEPS\n  \
                  commit login --token-file -            Sign in with an IAM short-lived token\n  \
                  commit whoami                          Confirm who you are\n  \
                  commit todos list                      See work assigned to you\n  \
                  commit todos add \"Ship the thing\" --to someone:tos\n\n\
                  TESTING\n  \
                  commit env create --name e2e ...       Create a sandboxed replica\n  \
                  commit --test <ENV_UUID> todos list    Run any command inside it\n\n\
                  Every command takes --help. State lives in ~/.silicon-commit.",
    propagate_version = true
)]
struct Cli {
    /// Run this command inside a testing environment.
    ///
    /// Takes the environment UUID whose key you have saved with
    /// `commit env use`, or pass the key itself with `--test-key`.
    #[arg(long = "test", global = true, value_name = "ENV_UUID")]
    test: Option<Uuid>,

    /// Run this command inside the testing environment opened by this key.
    #[arg(
        long = "test-key",
        global = true,
        value_name = "KEY",
        env = "COMMIT_TEST_KEY",
        conflicts_with = "test"
    )]
    test_key: Option<String>,

    /// Use a named profile instead of the current one.
    #[arg(long, global = true, value_name = "NAME")]
    profile: Option<String>,

    /// Print machine-readable JSON instead of a table.
    #[arg(long, global = true)]
    json: bool,

    /// Commit deployment to talk to.
    #[arg(
        long,
        global = true,
        value_name = "URL",
        env = "COMMIT_BASE_URL",
        default_value = "https://backend.commit.teamofsilicons.com"
    )]
    base_url: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Sign in with a short-lived token issued by Silicon IAM.
    #[command(
        long_about = "Sign in with a short-lived token issued by Silicon IAM.\n\n\
                      Commit never sees your IAM credentials. Complete IAM's own login, then \
                      hand the resulting short-lived token to this command. It is exchanged \
                      for a session that is stored under ~/.silicon-commit.",
        after_help = "EXAMPLES\n  \
                      commit login --token-file -                 Read the token from stdin\n  \
                      commit login --token-file ./slt.txt\n  \
                      commit login --token-file - --profile work  Sign in as a second identity\n\n\
                      NEXT\n  \
                      commit whoami\n  \
                      commit todos list"
    )]
    Login {
        /// File holding the short-lived token, or `-` for stdin.
        #[arg(long, default_value = "-", value_name = "PATH")]
        token_file: String,
        /// Name to store this session under.
        #[arg(long, default_value = "default", value_name = "NAME")]
        name: String,
    },

    /// Sign out and revoke the stored session at IAM.
    Logout {
        /// Also forget the profile locally.
        #[arg(long)]
        forget: bool,
    },

    /// Show who the current profile signs in as.
    Whoami,

    /// Manage stored sign-ins.
    #[command(subcommand)]
    Profiles(ProfileCommand),

    /// Work assigned to you, and work you delegated.
    #[command(subcommand, visible_alias = "todo")]
    Todos(TodoCommand),

    /// Projects Silicons take on.
    #[command(subcommand, visible_alias = "project")]
    Projects(ProjectCommand),

    /// Your webhook endpoint and what it is told about.
    #[command(subcommand, visible_alias = "notify")]
    Notifications(NotificationCommand),

    /// Sandboxed replicas of Commit to test against.
    #[command(subcommand, visible_alias = "env")]
    Environments(EnvironmentCommand),

    /// Check for and install a newer CLI.
    #[command(subcommand)]
    Update(UpdateCommand),

    /// Print the full guide for a topic.
    #[command(long_about = "Print the full guide for a topic.\n\n\
                      The CLI carries its own documentation so an agent can learn Commit \
                      without leaving the terminal.")]
    Docs {
        /// Topic to print; omit to list every topic.
        topic: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileCommand {
    /// List stored sign-ins.
    List,
    /// Make one profile the default for later commands.
    Use {
        /// Profile name.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum TodoCommand {
    /// List todos.
    #[command(
        long_about = "List todos.\n\n\
                      By default this shows work assigned to you, which includes work you \
                      assigned to yourself. Use --view delegated_by_me for work you handed to \
                      somebody else, and --view all for everything visible in the organization.",
        after_help = "EXAMPLES\n  \
                      commit todos list\n  \
                      commit todos list --view delegated_by_me\n  \
                      commit todos list --status blocked\n  \
                      commit todos list --assigned-to someone:tos --json"
    )]
    List(TodoListArgs),

    /// Create a todo and assign it.
    #[command(
        visible_alias = "create",
        long_about = "Create a todo and assign it.\n\n\
                      You become its assigner. Assign it to yourself to keep it on your own \
                      list, or to any Carbon or Silicon in the organization to delegate it.",
        after_help = "EXAMPLES\n  \
                      commit todos add \"Review the launch plan\" --to me\n  \
                      commit todos add \"Ship the fix\" --to ada:tos --status in_progress\n  \
                      commit todos add \"Draft copy\" --to ada:tos --description \"Two paragraphs\"\n\n\
                      NEXT\n  \
                      commit todos show <ID>\n  \
                      commit todos note <ID> \"…\"\n  \
                      commit todos watch <ID> --scope status_updates"
    )]
    Add {
        /// What needs doing.
        title: String,
        /// Public handle of the assignee, or `me`.
        #[arg(long = "to", value_name = "ACTOR_ID")]
        assigned_to: String,
        /// Longer description; formatting is preserved.
        #[arg(long)]
        description: Option<String>,
        /// Initial status.
        #[arg(long, default_value = "yet_to_do")]
        status: models::TodoStatus,
        /// Attachment URL; repeat for several.
        #[arg(long = "attachment", value_name = "URL")]
        attachments: Vec<String>,
    },

    /// Show one todo in full.
    Show {
        /// Todo UUID.
        id: Uuid,
    },

    /// Change a todo's title, description, assignee, or status.
    #[command(after_help = "EXAMPLES\n  \
                      commit todos set <ID> --status in_progress\n  \
                      commit todos set <ID> --to ada:tos\n  \
                      commit todos set <ID> --clear-description")]
    Set {
        /// Todo UUID.
        id: Uuid,
        /// Replacement title.
        #[arg(long)]
        title: Option<String>,
        /// Replacement description.
        #[arg(long, conflicts_with = "clear_description")]
        description: Option<String>,
        /// Remove the description.
        #[arg(long)]
        clear_description: bool,
        /// Reassign to this handle, or `me`.
        #[arg(long = "to", value_name = "ACTOR_ID")]
        assigned_to: Option<String>,
        /// Replacement status.
        #[arg(long)]
        status: Option<models::TodoStatus>,
    },

    /// Mark a todo done. Shorthand for `set --status completed`.
    Done {
        /// Todo UUID.
        id: Uuid,
    },

    /// Delete a todo.
    #[command(visible_alias = "rm")]
    Delete {
        /// Todo UUID.
        id: Uuid,
    },

    /// Read a todo's notes.
    Notes {
        /// Todo UUID.
        id: Uuid,
    },

    /// Attach a note to a todo.
    Note {
        /// Todo UUID.
        id: Uuid,
        /// Note body.
        body: String,
    },

    /// Subscribe to one todo's changes.
    #[command(long_about = "Subscribe to one todo's changes.\n\n\
                      Commit posts to the webhook endpoint on your notification settings. Set \
                      one first with `commit notifications set-webhook`.")]
    Watch {
        /// Todo UUID.
        id: Uuid,
        /// What to be told about.
        #[arg(long, default_value = "any_update")]
        scope: models::NotificationScope,
        /// Status to watch; repeat, and required with `--scope specific_statuses`.
        #[arg(long = "status", value_name = "STATUS")]
        statuses: Vec<models::TodoStatus>,
    },

    /// Stop being told about one todo.
    Unwatch {
        /// Todo UUID.
        id: Uuid,
    },
}

#[derive(Debug, Args)]
struct TodoListArgs {
    /// Which slice to show.
    #[arg(long, default_value = "assigned_to_me")]
    view: models::TodoView,
    /// Only this status.
    #[arg(long)]
    status: Option<models::TodoStatus>,
    /// Only work assigned to this handle.
    #[arg(long, value_name = "ACTOR_ID")]
    assigned_to: Option<String>,
    /// Only work assigned by this handle.
    #[arg(long, value_name = "ACTOR_ID")]
    assigned_by: Option<String>,
    /// Only work created at or after this RFC 3339 timestamp.
    #[arg(long, value_name = "RFC3339")]
    created_from: Option<String>,
    /// Only work created at or before this RFC 3339 timestamp.
    #[arg(long, value_name = "RFC3339")]
    created_to: Option<String>,
    /// Continue from a previous page.
    #[arg(long)]
    cursor: Option<String>,
    /// How many to return.
    #[arg(long)]
    limit: Option<u16>,
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// List projects.
    List {
        /// Only this status.
        #[arg(long)]
        status: Option<models::ProjectStatus>,
        /// Continue from a previous page.
        #[arg(long)]
        cursor: Option<String>,
        /// How many to return.
        #[arg(long)]
        limit: Option<u16>,
    },

    /// Start a project.
    #[command(
        visible_alias = "create",
        after_help = "NEXT\n  \
                      commit projects show <ID>\n  \
                      commit projects task add <ID> \"…\"\n  \
                      commit projects diary set <ID> --file notes.md\n  \
                      commit projects blocker <ID> \"…\" --description \"…\""
    )]
    New {
        /// Display name; its slug becomes the project ID.
        name: String,
        /// Initial status.
        #[arg(long, default_value = "yet_to_start")]
        status: models::ProjectStatus,
        /// Another participating Silicon; repeat for several.
        #[arg(long = "silicon", value_name = "ACTOR_ID")]
        silicons: Vec<String>,
    },

    /// Show one project in full.
    Show {
        /// Project UUID.
        id: Uuid,
    },

    /// Change a project's name, status, or participants.
    Set {
        /// Project UUID.
        id: Uuid,
        /// Replacement name.
        #[arg(long)]
        name: Option<String>,
        /// Replacement status. A project becomes `completed` only through
        /// `commit projects complete`.
        #[arg(long)]
        status: Option<models::ProjectStatus>,
        /// Replacement participant list; repeat for several.
        #[arg(long = "silicon", value_name = "ACTOR_ID")]
        silicons: Vec<String>,
    },

    /// Read or replace the project diary.
    #[command(subcommand)]
    Diary(DiaryCommand),

    /// Tasks and subtasks.
    #[command(subcommand)]
    Task(TaskCommand),

    /// Record something blocking the project.
    Blocker {
        /// Project UUID.
        id: Uuid,
        /// Short title.
        title: String,
        /// What is blocked and what would unblock it.
        #[arg(long)]
        description: String,
    },

    /// Record a milestone update.
    Update {
        /// Project UUID.
        id: Uuid,
        /// Short title.
        title: String,
        /// What happened.
        #[arg(long)]
        description: String,
    },

    /// Complete the project. This is the only route to `completed`.
    Complete {
        /// Project UUID.
        id: Uuid,
        /// Short title.
        title: String,
        /// What was delivered.
        #[arg(long)]
        description: String,
    },
}

#[derive(Debug, Subcommand)]
enum DiaryCommand {
    /// Print the diary.
    Show {
        /// Project UUID.
        id: Uuid,
    },
    /// Replace the diary with Markdown.
    Set {
        /// Project UUID.
        id: Uuid,
        /// File to read, or `-` for stdin.
        #[arg(long, default_value = "-", value_name = "PATH")]
        file: String,
    },
}

#[derive(Debug, Subcommand)]
enum TaskCommand {
    /// List a project's tasks.
    List {
        /// Project UUID.
        id: Uuid,
    },
    /// Add a task, or a subtask of another task.
    Add {
        /// Project UUID.
        id: Uuid,
        /// What needs doing.
        title: String,
        /// Longer description.
        #[arg(long)]
        description: Option<String>,
        /// Initial status.
        #[arg(long, default_value = "yet_to_do")]
        status: models::TodoStatus,
        /// Parent task, to create a subtask.
        #[arg(long, value_name = "TASK_UUID")]
        parent: Option<Uuid>,
    },
    /// Change a task's title, description, or status.
    Set {
        /// Project UUID.
        project_id: Uuid,
        /// Task UUID.
        task_id: Uuid,
        /// Replacement title.
        #[arg(long)]
        title: Option<String>,
        /// Replacement description.
        #[arg(long)]
        description: Option<String>,
        /// Replacement status.
        #[arg(long)]
        status: Option<models::TodoStatus>,
    },
}

#[derive(Debug, Subcommand)]
enum NotificationCommand {
    /// Show your webhook endpoint and list-wide subscription.
    Show,
    /// Set the endpoint Commit posts to.
    SetWebhook {
        /// HTTPS endpoint.
        url: String,
    },
    /// Remove the endpoint, which stops all delivery.
    ClearWebhook,
    /// Subscribe to your whole todo list.
    #[command(long_about = "Subscribe to your whole todo list.\n\n\
                      The subscription stays in force until you unsubscribe. Commit tells you \
                      about todos you assigned to somebody else — work you assigned to \
                      yourself does not notify you.")]
    Watch {
        /// What to be told about.
        #[arg(long, default_value = "any_update")]
        scope: models::NotificationScope,
        /// Status to watch; repeat, and required with `--scope specific_statuses`.
        #[arg(long = "status", value_name = "STATUS")]
        statuses: Vec<models::TodoStatus>,
    },
    /// Unsubscribe from your todo list.
    Unwatch,
}

#[derive(Debug, Subcommand)]
enum EnvironmentCommand {
    /// List the organization's testing environments.
    List,

    /// Create a testing environment.
    #[command(
        long_about = "Create a testing environment.\n\n\
                      A testing environment is a sandboxed replica of Commit: the same routes, \
                      rules, and responses, backed by its own database schema and paired with \
                      an IAM testing environment. It starts empty and holds at most 10 projects \
                      and 100 todos — a limit of the sandbox, not of Commit.\n\n\
                      Creating one returns a 32-character root key. Anyone holding it can use \
                      and clean the environment, so store it like a credential.",
        after_help = "EXAMPLE\n  \
                      commit env create --name checkout-e2e \\\n    \
                        --iam-environment-id <UUID> --iam-app-id acme>commit \\\n    \
                        --iam-environment-key <KEY> --iam-app-secret <SECRET>\n\n\
                      NEXT\n  \
                      commit env use <ENV_UUID> --key <KEY>\n  \
                      commit --test <ENV_UUID> todos list"
    )]
    Create {
        /// Name for the environment.
        #[arg(long)]
        name: String,
        /// Optional description.
        #[arg(long)]
        description: Option<String>,
        /// The IAM testing environment to pair with.
        #[arg(long, value_name = "UUID")]
        iam_environment_id: Uuid,
        /// The Commit application ID inside that IAM environment.
        #[arg(long, value_name = "APP_ID")]
        iam_app_id: String,
        /// That IAM environment's 32-character key.
        #[arg(long, value_name = "KEY")]
        iam_environment_key: String,
        /// The application secret issued inside that IAM environment.
        #[arg(long, value_name = "SECRET")]
        iam_app_secret: String,
        /// Webhook signing secret for the environment's IAM deliveries.
        #[arg(long, value_name = "SECRET", requires = "iam_webhook_key_version")]
        iam_webhook_secret: Option<String>,
        /// Key version bound to the webhook secret.
        #[arg(long, value_name = "N", requires = "iam_webhook_secret")]
        iam_webhook_key_version: Option<i64>,
    },

    /// Show one testing environment.
    Show {
        /// Environment UUID.
        id: Uuid,
    },

    /// Save an environment's key locally so `--test <UUID>` can find it.
    Use {
        /// Environment UUID.
        id: Uuid,
        /// The 32-character root key. Omitted, it is fetched from Commit.
        #[arg(long)]
        key: Option<String>,
    },

    /// Print an environment's current root key.
    Key {
        /// Environment UUID.
        id: Uuid,
    },

    /// Issue a new root key, revoking the previous one at once.
    Rotate {
        /// Environment UUID.
        id: Uuid,
    },

    /// Delete every row in an environment, keeping the environment itself.
    #[command(
        long_about = "Delete every row in an environment, keeping the environment itself.\n\n\
                      This needs the environment's key, so it is a test-only command: run it \
                      with --test or --test-key."
    )]
    Clean {
        /// Environment UUID.
        id: Uuid,
    },

    /// Delete an environment. Recoverable until its purge deadline.
    Delete {
        /// Environment UUID.
        id: Uuid,
    },

    /// Restore a deleted environment, which issues a new key.
    Restore {
        /// Environment UUID.
        id: Uuid,
    },
}

#[derive(Debug, Subcommand)]
enum UpdateCommand {
    /// Check crates.io and install a newer CLI if there is one.
    Run,
    /// Report the installed and latest versions.
    Check,
    /// Stop updating automatically.
    Disable,
    /// Resume updating automatically.
    Enable,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            output::failure(&error, json);
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let mut state = State::load()?;

    // Update checks run after the work, so they never delay a command, and a
    // failure to reach crates.io never fails one.
    let result = dispatch(&cli, &mut state).await;
    if let Some(version) = updater::maybe_update(&mut state).await {
        eprintln!("commit: updated to {version}; it takes effect on the next run");
    }
    result
}

async fn dispatch(cli: &Cli, state: &mut State) -> Result<()> {
    match &cli.command {
        Command::Docs { topic } => return docs::print(topic.as_deref()),
        Command::Update(command) => return update(command, state).await,
        Command::Profiles(command) => return profiles(command, state),
        Command::Login { token_file, name } => return login(cli, state, token_file, name).await,
        _ => {}
    }

    let client = authenticated_client(cli, state).await?;
    match &cli.command {
        Command::Whoami => {
            let identity = client.me().await?;
            output::identity(&identity, cli.json)
        }
        Command::Logout { forget } => logout(cli, state, &client, *forget).await,
        Command::Todos(command) => todos(cli, state, &client, command).await,
        Command::Projects(command) => projects(cli, &client, command).await,
        Command::Notifications(command) => notifications(cli, &client, command).await,
        Command::Environments(command) => environments(cli, state, &client, command).await,
        Command::Docs { .. }
        | Command::Update(_)
        | Command::Profiles(_)
        | Command::Login { .. } => {
            unreachable!("handled above")
        }
    }
}

/// Builds a client for the selected profile, refreshing the session when the
/// stored access token is close to expiry.
async fn authenticated_client(cli: &Cli, state: &mut State) -> Result<Client> {
    let (name, profile) = state.profile(cli.profile.as_deref())?;
    let name = name.to_owned();
    let mut profile = profile.clone();

    let base = if profile.base_url.is_empty() {
        cli.base_url.clone()
    } else {
        profile.base_url.clone()
    };
    let mut client = Client::new(&base)?;

    // Refresh a minute early rather than letting a command fail on a token
    // that expires mid-flight.
    if profile.expires_at.saturating_sub(now()) < 60 {
        let session = client
            .refresh(&profile.refresh_token, &idempotency_key("refresh"))
            .await
            .context("the stored session could not be refreshed; run `commit login` again")?;
        profile.access_token.clone_from(&session.access_token);
        profile.refresh_token.clone_from(&session.refresh_token);
        profile.expires_at = now() + session.expires_in;
        state.profiles.insert(name.clone(), profile.clone());
        state.save()?;
    }

    client = client.with_auth(profile.access_token.clone(), profile.org_id.clone());
    if let Some(key) = testing_key(cli, state)? {
        client = client.with_test_key(key)?;
    }
    Ok(client)
}

/// Resolves the testing key for this invocation, if any.
fn testing_key(cli: &Cli, state: &State) -> Result<Option<String>> {
    if let Some(key) = &cli.test_key {
        return Ok(Some(key.clone()));
    }
    let Some(id) = cli.test else {
        return Ok(None);
    };
    state
        .testing_keys
        .get(&id.to_string())
        .cloned()
        .map(Some)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no saved key for testing environment {id}\n\n\
                 Save one, or pass it directly:\n  \
                 commit env use {id} --key <KEY>\n  \
                 commit --test-key <KEY> <command>"
            )
        })
}

async fn login(cli: &Cli, state: &mut State, token_file: &str, name: &str) -> Result<()> {
    let token = read_input(token_file)
        .context("read the short-lived token")?
        .trim()
        .to_owned();
    if token.is_empty() {
        bail!(
            "no short-lived token was supplied\n\n\
             Complete IAM's login, then pass the token it returns:\n  \
             commit login --token-file -\n  \
             commit login --token-file ./slt.txt"
        );
    }

    let mut client = Client::new(&cli.base_url)?;
    if let Some(key) = testing_key(cli, state)? {
        client = client.with_test_key(key)?;
    }
    let session = client.login(&token, &idempotency_key("login")).await?;

    state.profiles.insert(
        name.to_owned(),
        store::Profile {
            base_url: cli.base_url.clone(),
            org_id: session.org_id.clone(),
            access_token: session.access_token.clone(),
            refresh_token: session.refresh_token.clone(),
            expires_at: now() + session.expires_in,
            actor_id: session.actor.id.clone(),
            actor_type: format!("{:?}", session.actor.actor_type).to_lowercase(),
        },
    );
    state.current.get_or_insert_with(|| name.to_owned());
    state.save()?;

    output::login(&session, name, cli.json)
}

async fn logout(cli: &Cli, state: &mut State, client: &Client, forget: bool) -> Result<()> {
    let (name, profile) = state.profile(cli.profile.as_deref())?;
    let name = name.to_owned();
    let refresh_token = profile.refresh_token.clone();
    client
        .logout(&refresh_token, &idempotency_key("logout"))
        .await?;
    if forget {
        state.profiles.remove(&name);
        if state.current.as_deref() == Some(name.as_str()) {
            state.current = state.profiles.keys().next().cloned();
        }
    }
    state.save()?;
    output::note(
        &if forget {
            format!("Signed out and forgot profile `{name}`.")
        } else {
            format!("Signed out of profile `{name}`; its tokens are revoked.")
        },
        cli.json,
    )
}

fn profiles(command: &ProfileCommand, state: &mut State) -> Result<()> {
    match command {
        ProfileCommand::List => {
            if state.profiles.is_empty() {
                println!("No profiles yet.\n\nSign in with:\n  commit login --token-file -");
                return Ok(());
            }
            for (name, profile) in &state.profiles {
                let marker = if state.current.as_deref() == Some(name.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!(
                    "{marker} {name}\t{}\t{}\t{}",
                    profile.actor_id, profile.org_id, profile.base_url
                );
            }
            Ok(())
        }
        ProfileCommand::Use { name } => {
            if !state.profiles.contains_key(name) {
                bail!("profile `{name}` is not signed in\n\nSee what is:\n  commit profiles list");
            }
            state.current = Some(name.clone());
            state.save()?;
            println!("Now using profile `{name}`.");
            Ok(())
        }
    }
}

async fn update(command: &UpdateCommand, state: &mut State) -> Result<()> {
    match command {
        UpdateCommand::Check => {
            let current = env!("CARGO_PKG_VERSION");
            match updater::latest_version().await? {
                Some(latest) if latest.to_string() != current => {
                    println!("commit {current} is installed; {latest} is available.");
                    println!("\nInstall it with:\n  commit update run");
                }
                Some(_) => println!("commit {current} is the newest published version."),
                None => println!(
                    "commit {current} is installed; crates.io could not be reached for a comparison."
                ),
            }
            Ok(())
        }
        UpdateCommand::Run => match updater::latest_version().await? {
            Some(latest) if latest.to_string() != env!("CARGO_PKG_VERSION") => {
                updater::install(&latest).await?;
                println!("Updated to {latest}; it takes effect on the next run.");
                Ok(())
            }
            _ => {
                println!("Already on the newest published version.");
                Ok(())
            }
        },
        UpdateCommand::Disable => {
            state.auto_update_disabled = true;
            state.save()?;
            println!(
                "Automatic updates are off.\n\nCheck by hand with:\n  commit update check\n  commit update run"
            );
            Ok(())
        }
        UpdateCommand::Enable => {
            state.auto_update_disabled = false;
            state.save()?;
            println!("Automatic updates are on; the CLI checks crates.io at most once an hour.");
            Ok(())
        }
    }
}

async fn todos(cli: &Cli, state: &State, client: &Client, command: &TodoCommand) -> Result<()> {
    match command {
        TodoCommand::List(args) => {
            let query = models::TodoQuery {
                view: args.view,
                status: args.status,
                assigned_to: resolve_actor(args.assigned_to.as_deref(), cli, state)?,
                assigned_by: resolve_actor(args.assigned_by.as_deref(), cli, state)?,
                created_from: args.created_from.clone(),
                created_to: args.created_to.clone(),
                cursor: args.cursor.clone(),
                limit: args.limit,
            };
            let page = client.todos(&query).await?;
            output::todos(&page, args.view, cli.json)
        }
        TodoCommand::Add {
            title,
            assigned_to,
            description,
            status,
            attachments,
        } => {
            let assigned_to = resolve_actor(Some(assigned_to), cli, state)?
                .ok_or_else(|| anyhow::anyhow!("--to requires an actor handle, or `me`"))?;
            let created = client
                .create_todo(
                    &models::TodoCreate {
                        title: title.clone(),
                        description: description.clone(),
                        assigned_to,
                        status: *status,
                        attachments: attachments.clone(),
                    },
                    &idempotency_key("todo-create"),
                )
                .await?;
            output::created(
                "todo",
                created.id,
                &[
                    format!("commit todos show {}", created.id),
                    format!("commit todos note {} \"…\"", created.id),
                    format!("commit todos watch {} --scope status_updates", created.id),
                ],
                cli.json,
            )
        }
        TodoCommand::Show { id } => {
            let todo = client.todo(*id).await?;
            output::todo(&todo, cli.json)
        }
        TodoCommand::Set {
            id,
            title,
            description,
            clear_description,
            assigned_to,
            status,
        } => {
            let mut patch = models::TodoPatch {
                title: title.clone(),
                description: description.clone().map(Some),
                assigned_to: resolve_actor(assigned_to.as_deref(), cli, state)?,
                status: *status,
                attachments: None,
            };
            if *clear_description {
                patch = patch.clear_description();
            }
            if patch.is_empty() {
                bail!(
                    "nothing to change\n\nPick at least one:\n  \
                     --title  --description  --clear-description  --to  --status"
                );
            }
            let todo = client
                .update_todo(*id, &patch, &idempotency_key("todo-update"))
                .await?;
            output::todo(&todo, cli.json)
        }
        TodoCommand::Done { id } => {
            let todo = client
                .update_todo(
                    *id,
                    &models::TodoPatch {
                        status: Some(models::TodoStatus::Completed),
                        ..models::TodoPatch::default()
                    },
                    &idempotency_key("todo-done"),
                )
                .await?;
            output::todo(&todo, cli.json)
        }
        TodoCommand::Delete { id } => {
            client
                .delete_todo(*id, &idempotency_key("todo-delete"))
                .await?;
            output::note(&format!("Deleted todo {id}."), cli.json)
        }
        TodoCommand::Notes { id } => {
            let notes = client.todo_notes(*id).await?;
            output::notes(&notes, cli.json)
        }
        TodoCommand::Note { id, body } => {
            let created = client
                .add_todo_note(*id, body, &idempotency_key("todo-note"))
                .await?;
            output::created(
                "note",
                created.id,
                &[format!("commit todos notes {id}")],
                cli.json,
            )
        }
        TodoCommand::Watch {
            id,
            scope,
            statuses,
        } => {
            let rule = subscription_rule(*scope, statuses)?;
            let current = client.todo_subscription(*id).await?;
            let updated = client
                .set_todo_subscription(
                    *id,
                    Some(&rule),
                    current.version,
                    &idempotency_key("todo-watch"),
                )
                .await?;
            output::subscription(updated.subscription.as_ref(), cli.json)
        }
        TodoCommand::Unwatch { id } => {
            let current = client.todo_subscription(*id).await?;
            client
                .set_todo_subscription(*id, None, current.version, &idempotency_key("todo-unwatch"))
                .await?;
            output::note(&format!("No longer watching todo {id}."), cli.json)
        }
    }
}

async fn projects(cli: &Cli, client: &Client, command: &ProjectCommand) -> Result<()> {
    match command {
        ProjectCommand::List {
            status,
            cursor,
            limit,
        } => {
            let page = client.projects(*status, cursor.as_deref(), *limit).await?;
            output::projects(&page, cli.json)
        }
        ProjectCommand::New {
            name,
            status,
            silicons,
        } => {
            let created = client
                .create_project(
                    &models::ProjectCreate {
                        name: name.clone(),
                        status: *status,
                        silicon_ids: silicons.clone(),
                    },
                    &idempotency_key("project-create"),
                )
                .await?;
            output::created(
                "project",
                created.id,
                &[
                    format!("commit projects show {}", created.id),
                    format!("commit projects task add {} \"…\"", created.id),
                    format!("commit projects diary set {} --file notes.md", created.id),
                ],
                cli.json,
            )
        }
        ProjectCommand::Show { id } => {
            let project = client.project(*id).await?;
            output::project(&project, cli.json)
        }
        ProjectCommand::Set {
            id,
            name,
            status,
            silicons,
        } => {
            let patch = models::ProjectPatch {
                name: name.clone(),
                status: *status,
                silicon_ids: (!silicons.is_empty()).then(|| silicons.clone()),
            };
            if patch.is_empty() {
                bail!("nothing to change\n\nPick at least one:\n  --name  --status  --silicon");
            }
            if patch.status == Some(models::ProjectStatus::Completed) {
                bail!(
                    "a project becomes `completed` only through its completion entry\n\n\
                     Complete it with:\n  commit projects complete {id} \"<title>\" --description \"<what shipped>\""
                );
            }
            let project = client
                .update_project(*id, &patch, &idempotency_key("project-update"))
                .await?;
            output::project(&project, cli.json)
        }
        ProjectCommand::Diary(DiaryCommand::Show { id }) => {
            let diary = client.diary(*id).await?;
            output::diary(&diary, cli.json)
        }
        ProjectCommand::Diary(DiaryCommand::Set { id, file }) => {
            let body = read_input(file).context("read the diary body")?;
            let current = client.diary(*id).await?;
            let diary = client
                .set_diary(
                    *id,
                    &body,
                    current.version,
                    &idempotency_key("project-diary"),
                )
                .await?;
            output::diary(&diary, cli.json)
        }
        ProjectCommand::Task(TaskCommand::List { id }) => {
            let tasks = client.project_tasks(*id).await?;
            output::tasks(&tasks, cli.json)
        }
        ProjectCommand::Task(TaskCommand::Add {
            id,
            title,
            description,
            status,
            parent,
        }) => {
            let created = client
                .create_project_task(
                    *id,
                    &models::ProjectTaskCreate {
                        title: title.clone(),
                        description: description.clone(),
                        status: *status,
                        parent_task_id: *parent,
                    },
                    &idempotency_key("project-task"),
                )
                .await?;
            output::created(
                "task",
                created.id,
                &[format!("commit projects task list {id}")],
                cli.json,
            )
        }
        ProjectCommand::Task(TaskCommand::Set {
            project_id,
            task_id,
            title,
            description,
            status,
        }) => {
            let task = client
                .update_project_task(
                    *project_id,
                    *task_id,
                    &models::ProjectTaskPatch {
                        title: title.clone(),
                        description: description.clone().map(Some),
                        status: *status,
                    },
                    &idempotency_key("project-task-update"),
                )
                .await?;
            output::task(&task, cli.json)
        }
        ProjectCommand::Blocker {
            id,
            title,
            description,
        } => {
            let created = client
                .create_blocker(
                    *id,
                    &models::ProjectEntryCreate {
                        title: title.clone(),
                        description: description.clone(),
                    },
                    &idempotency_key("project-blocker"),
                )
                .await?;
            output::created(
                "blocker",
                created.id,
                &[format!("commit projects show {id}")],
                cli.json,
            )
        }
        ProjectCommand::Update {
            id,
            title,
            description,
        } => {
            let created = client
                .create_update(
                    *id,
                    &models::ProjectEntryCreate {
                        title: title.clone(),
                        description: description.clone(),
                    },
                    &idempotency_key("project-update-entry"),
                )
                .await?;
            output::created(
                "update",
                created.id,
                &[format!("commit projects show {id}")],
                cli.json,
            )
        }
        ProjectCommand::Complete {
            id,
            title,
            description,
        } => {
            let created = client
                .complete_project(
                    *id,
                    &models::ProjectEntryCreate {
                        title: title.clone(),
                        description: description.clone(),
                    },
                    &idempotency_key("project-complete"),
                )
                .await?;
            output::created(
                "completion",
                created.id,
                &[format!("commit projects show {id}")],
                cli.json,
            )
        }
    }
}

async fn notifications(cli: &Cli, client: &Client, command: &NotificationCommand) -> Result<()> {
    match command {
        NotificationCommand::Show => {
            let settings = client.notification_settings().await?;
            output::notification_settings(&settings, cli.json)
        }
        NotificationCommand::SetWebhook { url } => {
            let current = client.notification_settings().await?;
            let settings = client
                .set_notification_settings(
                    &models::NotificationSettingsUpdate {
                        webhook_url: Some(url.clone()),
                        todo_list_subscription: current.todo_list_subscription.clone(),
                    },
                    current.version,
                    &idempotency_key("webhook-set"),
                )
                .await?;
            output::notification_settings(&settings, cli.json)
        }
        NotificationCommand::ClearWebhook => {
            let current = client.notification_settings().await?;
            let settings = client
                .set_notification_settings(
                    &models::NotificationSettingsUpdate {
                        webhook_url: None,
                        todo_list_subscription: current.todo_list_subscription.clone(),
                    },
                    current.version,
                    &idempotency_key("webhook-clear"),
                )
                .await?;
            output::notification_settings(&settings, cli.json)
        }
        NotificationCommand::Watch { scope, statuses } => {
            let rule = subscription_rule(*scope, statuses)?;
            let current = client.notification_settings().await?;
            if current.webhook_url.is_none() {
                eprintln!(
                    "commit: no webhook endpoint is set, so nothing will be delivered yet.\n\
                     Set one with:\n  commit notifications set-webhook <URL>"
                );
            }
            let settings = client
                .set_notification_settings(
                    &models::NotificationSettingsUpdate {
                        webhook_url: current.webhook_url.clone(),
                        todo_list_subscription: Some(rule),
                    },
                    current.version,
                    &idempotency_key("list-watch"),
                )
                .await?;
            output::notification_settings(&settings, cli.json)
        }
        NotificationCommand::Unwatch => {
            let current = client.notification_settings().await?;
            let settings = client
                .set_notification_settings(
                    &models::NotificationSettingsUpdate {
                        webhook_url: current.webhook_url.clone(),
                        todo_list_subscription: None,
                    },
                    current.version,
                    &idempotency_key("list-unwatch"),
                )
                .await?;
            output::notification_settings(&settings, cli.json)
        }
    }
}

async fn environments(
    cli: &Cli,
    state: &mut State,
    client: &Client,
    command: &EnvironmentCommand,
) -> Result<()> {
    match command {
        EnvironmentCommand::List => {
            let environments = client.testing_environments().await?;
            output::environments(&environments, cli.json)
        }
        EnvironmentCommand::Create {
            name,
            description,
            iam_environment_id,
            iam_app_id,
            iam_environment_key,
            iam_app_secret,
            iam_webhook_secret,
            iam_webhook_key_version,
        } => {
            let created = client
                .create_testing_environment(&models::TestingEnvironmentCreate {
                    name: name.clone(),
                    description: description.clone(),
                    iam_environment_id: *iam_environment_id,
                    iam_app_id: iam_app_id.clone(),
                    iam_environment_key: iam_environment_key.clone(),
                    iam_app_secret: iam_app_secret.clone(),
                    iam_webhook_secret: iam_webhook_secret.clone(),
                    iam_webhook_key_version: *iam_webhook_key_version,
                })
                .await?;
            // Saving the key here is what makes `--test <UUID>` work without
            // the caller handling the secret again.
            state.testing_keys.insert(
                created.environment.environment_id.to_string(),
                created.key.clone(),
            );
            state.save()?;
            output::environment_created(&created, cli.json)
        }
        EnvironmentCommand::Show { id } => {
            let environment = client.testing_environment(*id).await?;
            output::environment(&environment, cli.json)
        }
        EnvironmentCommand::Use { id, key } => {
            let key = match key {
                Some(key) => key.clone(),
                None => client.testing_environment_key(*id).await?.key,
            };
            state.testing_keys.insert(id.to_string(), key);
            state.save()?;
            output::note(
                &format!(
                    "Saved the key for testing environment {id}.\n\n\
                     Run any command inside it:\n  commit --test {id} todos list"
                ),
                cli.json,
            )
        }
        EnvironmentCommand::Key { id } => {
            let key = client.testing_environment_key(*id).await?;
            output::key(&key.key, cli.json)
        }
        EnvironmentCommand::Rotate { id } => {
            let key = client.rotate_testing_environment_key(*id).await?;
            state.testing_keys.insert(id.to_string(), key.key.clone());
            state.save()?;
            output::key(&key.key, cli.json)
        }
        EnvironmentCommand::Clean { id } => {
            if !client.is_testing() {
                bail!(
                    "cleaning an environment needs its key, so this is a test-only command\n\n\
                     Run it against the environment:\n  commit --test {id} env clean {id}\n  \
                     commit --test-key <KEY> env clean {id}"
                );
            }
            client.clean_testing_environment(*id).await?;
            output::note(
                &format!("Emptied testing environment {id}; its key still works."),
                cli.json,
            )
        }
        EnvironmentCommand::Delete { id } => {
            client.delete_testing_environment(*id).await?;
            state.testing_keys.remove(&id.to_string());
            state.save()?;
            output::note(
                &format!(
                    "Deleted testing environment {id}; its key no longer works.\n\n\
                     Recover it before its purge deadline with:\n  commit env restore {id}"
                ),
                cli.json,
            )
        }
        EnvironmentCommand::Restore { id } => {
            let key = client.restore_testing_environment(*id).await?;
            state.testing_keys.insert(id.to_string(), key.key.clone());
            state.save()?;
            output::key(&key.key, cli.json)
        }
    }
}

/// Turns `me` into the signed-in profile's own handle.
fn resolve_actor(value: Option<&str>, cli: &Cli, state: &State) -> Result<Option<String>> {
    match value {
        Some("me") => {
            let (_, profile) = state.profile(cli.profile.as_deref())?;
            Ok(Some(profile.actor_id.clone()))
        }
        Some(other) => Ok(Some(other.to_owned())),
        None => Ok(None),
    }
}

fn subscription_rule(
    scope: models::NotificationScope,
    statuses: &[models::TodoStatus],
) -> Result<models::NotificationRule> {
    if scope == models::NotificationScope::SpecificStatuses && statuses.is_empty() {
        bail!(
            "--scope specific_statuses needs at least one --status\n\n\
             For example:\n  --scope specific_statuses --status completed --status blocked"
        );
    }
    if scope != models::NotificationScope::SpecificStatuses && !statuses.is_empty() {
        bail!(
            "--status applies only to --scope specific_statuses\n\n\
             Either drop --status, or ask for those statuses explicitly:\n  \
             --scope specific_statuses --status <STATUS>"
        );
    }
    Ok(models::NotificationRule {
        scope,
        statuses: statuses.to_vec(),
    })
}

/// Reads a file, or stdin when the path is `-`.
fn read_input(path: &str) -> Result<String> {
    use std::io::Read as _;

    if path == "-" {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        Ok(buffer)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("read {path}"))
    }
}

/// Builds a fresh idempotency key for one new operation.
///
/// A retry must reuse its key, which is why this is called once per command
/// rather than once per attempt.
fn idempotency_key(operation: &str) -> String {
    format!("{operation}-{}", Uuid::new_v4())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0))
}
