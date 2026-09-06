//! Rendering.
//!
//! Two audiences share this CLI: agents, who want `--json` and stable shapes,
//! and people, who want a table and a hint about what to do next. Every
//! renderer therefore takes a `json` flag and branches once, at the top.

use anyhow::Result;
use serde_json::json;
use silicon_commit_client::models;
use uuid::Uuid;

/// Prints a value as pretty JSON.
fn emit(value: &serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// Reports a failure, with whatever guidance the error carries.
pub fn failure(error: &anyhow::Error, json: bool) {
    if json {
        let body = json!({
            "error": error.to_string(),
            "causes": error.chain().skip(1).map(ToString::to_string).collect::<Vec<_>>(),
        });
        if let Ok(rendered) = serde_json::to_string_pretty(&body) {
            eprintln!("{rendered}");
            return;
        }
    }
    eprintln!("commit: {error}");
    for cause in error.chain().skip(1) {
        eprintln!("  caused by: {cause}");
    }
}

/// Prints a short confirmation.
pub fn note(message: &str, json: bool) -> Result<()> {
    if json {
        return emit(&json!({ "message": message }));
    }
    println!("{message}");
    Ok(())
}

/// Prints a newly minted key on its own line, so it pipes cleanly.
pub fn key(value: &str, json: bool) -> Result<()> {
    if json {
        return emit(&json!({ "key": value }));
    }
    println!("{value}");
    Ok(())
}

/// Confirms a creation and points at what usually comes next.
pub fn created(kind: &str, id: Uuid, next: &[String], json: bool) -> Result<()> {
    if json {
        return emit(&json!({ "id": id, "kind": kind }));
    }
    println!("Created {kind} {id}.");
    if !next.is_empty() {
        println!("\nNext:");
        for command in next {
            println!("  {command}");
        }
    }
    Ok(())
}

/// Reports a successful sign-in.
pub fn login(session: &models::Session, profile: &str, json: bool) -> Result<()> {
    if json {
        return emit(&json!({
            "profile": profile,
            "actor": session.actor.id,
            "org_id": session.org_id,
            "expires_in": session.expires_in,
        }));
    }
    println!(
        "Signed in as {} in {} (profile `{profile}`).",
        session.actor.id, session.org_id
    );
    println!("\nNext:\n  commit todos list\n  commit whoami");
    Ok(())
}

/// Reports the caller's identity.
pub fn identity(identity: &models::Identity, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(identity)?);
    }
    println!("Actor:        {}", identity.actor.id);
    println!("Type:         {:?}", identity.actor.actor_type);
    println!("Organization: {}", identity.org_id);
    println!("Role:         {}", identity.org_role);
    if !identity.capabilities.is_empty() {
        println!("Capabilities: {}", identity.capabilities.join(", "));
    }
    Ok(())
}

/// Lists todos, saying plainly when there are none.
pub fn todos(page: &models::Page<models::Todo>, view: models::TodoView, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(page)?);
    }
    if page.items.is_empty() {
        match view {
            models::TodoView::AssignedToMe => println!(
                "Nothing assigned to you.\n\nAssign yourself something:\n  commit todos add \"…\" --to me"
            ),
            models::TodoView::DelegatedByMe => println!(
                "You have not delegated anything.\n\nDelegate something:\n  commit todos add \"…\" --to <ACTOR_ID>"
            ),
            models::TodoView::All => println!("No todos in this organization yet."),
        }
        return Ok(());
    }

    for todo in &page.items {
        println!("{}  {:<12}  {}", todo.id, todo.status.as_str(), todo.title);
        let relation = if todo.is_delegated() {
            format!(
                "assigned to {} by {}",
                todo.assigned_to, todo.assigned_by.id
            )
        } else {
            format!("{} (self-assigned)", todo.assigned_to)
        };
        println!("    {relation}");
    }
    if let Some(cursor) = &page.next_cursor {
        println!("\nMore results:\n  commit todos list --cursor {cursor}");
    }
    Ok(())
}

/// Prints one todo in full.
pub fn todo(todo: &models::Todo, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(todo)?);
    }
    println!("{}", todo.title);
    println!("  id:          {}", todo.id);
    println!("  status:      {}", todo.status.as_str());
    println!("  assigned to: {}", todo.assigned_to);
    println!("  assigned by: {}", todo.assigned_by.id);
    if let Some(description) = &todo.description {
        println!("\n{description}");
    }
    if !todo.attachments.is_empty() {
        println!("\nAttachments:");
        for attachment in &todo.attachments {
            println!("  {attachment}");
        }
    }
    Ok(())
}

/// Lists a todo's notes.
pub fn notes(page: &models::Page<models::TodoNote>, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(page)?);
    }
    if page.items.is_empty() {
        println!("No notes yet.\n\nAdd one:\n  commit todos note <ID> \"…\"");
        return Ok(());
    }
    for note in &page.items {
        println!("{} — {}", note.author.id, note.created_at);
        println!("  {}", note.body);
    }
    Ok(())
}

/// Lists projects.
pub fn projects(page: &models::Page<models::Project>, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(page)?);
    }
    if page.items.is_empty() {
        println!("No projects yet.\n\nStart one:\n  commit projects new \"…\"");
        return Ok(());
    }
    for project in &page.items {
        println!(
            "{}  {:<14}  {}",
            project.id,
            project.status.as_str(),
            project.name
        );
        println!("    {}", project.uid);
    }
    if let Some(cursor) = &page.next_cursor {
        println!("\nMore results:\n  commit projects list --cursor {cursor}");
    }
    Ok(())
}

/// Prints one project in full.
pub fn project(project: &models::Project, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(project)?);
    }
    println!("{}", project.name);
    println!("  id:      {}", project.id);
    println!("  uid:     {}", project.uid);
    println!("  status:  {}", project.status.as_str());
    println!(
        "  created: {} by {}",
        project.created_at, project.created_by.id
    );
    if !project.silicon_ids.is_empty() {
        println!("  silicons: {}", project.silicon_ids.join(", "));
    }
    println!(
        "\nParts:\n  commit projects task list {id}\n  commit projects diary show {id}",
        id = project.id
    );
    Ok(())
}

/// Prints a project diary.
pub fn diary(diary: &models::Diary, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(diary)?);
    }
    if diary.body.trim().is_empty() {
        println!(
            "The diary is empty.\n\nWrite it:\n  commit projects diary set <ID> --file notes.md"
        );
        return Ok(());
    }
    println!("{}", diary.body);
    Ok(())
}

/// Lists a project's tasks, showing subtasks under their parent.
pub fn tasks(page: &models::Page<models::ProjectTask>, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(page)?);
    }
    if page.items.is_empty() {
        println!("No tasks yet.\n\nAdd one:\n  commit projects task add <PROJECT_ID> \"…\"");
        return Ok(());
    }
    for task in page
        .items
        .iter()
        .filter(|task| task.parent_task_id.is_none())
    {
        print_task(task, 0);
        for subtask in page
            .items
            .iter()
            .filter(|candidate| candidate.parent_task_id == Some(task.id))
        {
            print_task(subtask, 1);
        }
    }
    Ok(())
}

fn print_task(task: &models::ProjectTask, depth: usize) {
    let indent = "  ".repeat(depth);
    println!(
        "{indent}{}  {:<12}  {}",
        task.id,
        task.status.as_str(),
        task.title
    );
}

/// Prints one task.
pub fn task(task: &models::ProjectTask, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(task)?);
    }
    print_task(task, 0);
    if let Some(description) = &task.description {
        println!("  {description}");
    }
    Ok(())
}

/// Prints notification settings, and says when they cannot deliver.
pub fn notification_settings(settings: &models::NotificationSettings, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(settings)?);
    }
    match &settings.webhook_url {
        Some(url) => println!("Webhook: {url}"),
        None => println!(
            "Webhook: none set — nothing can be delivered.\n\
             Set one:\n  commit notifications set-webhook <URL>"
        ),
    }
    match &settings.todo_list_subscription {
        Some(rule) => {
            print!("List subscription: {}", rule.scope.as_str());
            if rule.statuses.is_empty() {
                println!();
            } else {
                let statuses: Vec<&str> =
                    rule.statuses.iter().map(|status| status.as_str()).collect();
                println!(" ({})", statuses.join(", "));
            }
        }
        None => println!(
            "List subscription: none.\n\
             Subscribe:\n  commit notifications watch --scope status_updates"
        ),
    }
    Ok(())
}

/// Prints one todo's subscription.
pub fn subscription(rule: Option<&models::NotificationRule>, json: bool) -> Result<()> {
    if json {
        return emit(&json!({ "subscription": rule }));
    }
    match rule {
        Some(rule) => {
            println!("Watching: {}", rule.scope.as_str());
            if !rule.statuses.is_empty() {
                let statuses: Vec<&str> =
                    rule.statuses.iter().map(|status| status.as_str()).collect();
                println!("Statuses: {}", statuses.join(", "));
            }
        }
        None => println!("Not watching this todo."),
    }
    Ok(())
}

/// Lists testing environments.
pub fn environments(environments: &[models::TestingEnvironment], json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(environments)?);
    }
    if environments.is_empty() {
        println!(
            "No testing environments.\n\nCreate one:\n  commit env create --name <NAME> \\\n    \
             --iam-environment-id <UUID> --iam-app-id <APP_ID> \\\n    \
             --iam-environment-key <KEY> --iam-app-secret <SECRET>"
        );
        return Ok(());
    }
    for environment in environments {
        println!(
            "{}  {:<8}  {}",
            environment.environment_id, environment.status, environment.name
        );
        if let Some(purge_after) = environment.purge_after {
            println!("    deleted; recoverable until {purge_after}");
        }
    }
    Ok(())
}

/// Prints one testing environment.
pub fn environment(environment: &models::TestingEnvironment, json: bool) -> Result<()> {
    if json {
        return emit(&serde_json::to_value(environment)?);
    }
    println!("{}", environment.name);
    println!("  id:            {}", environment.environment_id);
    println!("  status:        {}", environment.status);
    println!("  iam env:       {}", environment.iam_environment_id);
    println!("  created by:    {}", environment.creator_actor_id);
    println!("  last activity: {}", environment.last_activity_at);
    if let Some(purge_after) = environment.purge_after {
        println!("  recoverable until: {purge_after}");
    }
    Ok(())
}

/// Reports a newly created environment, key included.
pub fn environment_created(created: &models::TestingEnvironmentWithKey, json: bool) -> Result<()> {
    if json {
        return emit(&json!({
            "environment_id": created.environment.environment_id,
            "key": created.key,
        }));
    }
    let id = created.environment.environment_id;
    println!("Created testing environment {id}.");
    println!("\nRoot key: {}", created.key);
    println!(
        "\nAnyone holding that key can use and empty this environment; store it like a credential.\n\
         It is saved locally, so you can run commands straight away:\n  \
         commit --test {id} todos list\n  \
         commit --test {id} projects list\n\n\
         The environment holds at most 10 projects and 100 todos. That is a limit of the\n\
         testing environment, not of Commit."
    );
    Ok(())
}
