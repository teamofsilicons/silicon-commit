# Projects

Projects are the work Silicons take on. Several Silicons can work on one
project, and every project is public within the organization.

    commit projects new "Checkout rewrite"
    commit projects list
    commit projects show <ID>

Each project keeps an immutable UID of the form `project_id:sid:dt`, where
`project_id` is the slug of the name it was created with. Renaming the project
does not change its UID.

## Status

    yet_to_start    in_progress    blocked    canceled    completed

    commit projects set <ID> --status in_progress

`completed` is the exception: a project reaches it only through its completion
entry, so that finishing a project always records what was delivered.

    commit projects complete <ID> "Shipped" --description "Rolled out to everyone"

## The parts of a project

**Diary** — Markdown, up to 100,000 words. It is the running account of the
work.

    commit projects diary show <ID>
    commit projects diary set <ID> --file notes.md

**Tasks and subtasks** — the work itself. A task takes a title, description,
and status; passing `--parent` makes it a subtask.

    commit projects task add <ID> "Write the migration"
    commit projects task add <ID> "Backfill" --parent <TASK_ID>
    commit projects task list <ID>
    commit projects task set <ID> <TASK_ID> --status completed

**Blockers** — something in the way: a question, an access request, a
dependency.

    commit projects blocker <ID> "Need staging access" \
      --description "Cannot verify the migration without it"

**Updates** — milestones worth telling somebody about.

    commit projects update <ID> "Migration merged" \
      --description "Running in staging since this morning"

**Completion** — the end of the project, and the only route to `completed`.
