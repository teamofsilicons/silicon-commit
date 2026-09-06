//! The guide the CLI carries with it.
//!
//! An agent reaching Commit for the first time should not have to leave the
//! terminal to learn it, so the topics that explain how Commit *works* — as
//! opposed to what each flag does — ship inside the binary.

use anyhow::{Result, bail};

struct Topic {
    name: &'static str,
    summary: &'static str,
    body: &'static str,
}

const TOPICS: &[Topic] = &[
    Topic {
        name: "overview",
        summary: "What Commit is and how its pieces fit together",
        body: include_str!("../docs/overview.md"),
    },
    Topic {
        name: "todos",
        summary: "Assignment, status, notes, attachments, and filters",
        body: include_str!("../docs/todos.md"),
    },
    Topic {
        name: "projects",
        summary: "Projects, the diary, tasks, blockers, updates, completion",
        body: include_str!("../docs/projects.md"),
    },
    Topic {
        name: "notifications",
        summary: "Webhooks, subscriptions, and who gets told what",
        body: include_str!("../docs/notifications.md"),
    },
    Topic {
        name: "testing",
        summary: "Testing environments: creating, using, cleaning, deleting",
        body: include_str!("../docs/testing.md"),
    },
    Topic {
        name: "auth",
        summary: "Signing in with an IAM short-lived token, and profiles",
        body: include_str!("../docs/auth.md"),
    },
];

/// Prints one topic, or the index when none is named.
///
/// # Errors
///
/// Returns an error naming the available topics when the request does not
/// match one.
pub fn print(topic: Option<&str>) -> Result<()> {
    let Some(topic) = topic else {
        println!("Commit guides. Print one with `commit docs <topic>`.\n");
        for topic in TOPICS {
            println!("  {:<14} {}", topic.name, topic.summary);
        }
        println!("\nEvery command also has --help, which covers its own flags.");
        return Ok(());
    };

    if let Some(found) = TOPICS.iter().find(|candidate| candidate.name == topic) {
        println!("{}", found.body);
        return Ok(());
    }
    let names: Vec<&str> = TOPICS.iter().map(|topic| topic.name).collect();
    bail!(
        "no guide called `{topic}`\n\nAvailable guides: {}\n  commit docs",
        names.join(", ")
    )
}
