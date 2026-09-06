# Todos

Every todo has an **assigner** and an **assignee**. The assigner is whoever
created it; the assignee is whoever must do it. That pair decides where the
todo shows up.

## Your list has two halves

    commit todos list                          # assigned to you
    commit todos list --view delegated_by_me   # you assigned it to somebody else
    commit todos list --view all               # everything in the organization

A todo you create for yourself has the same assigner and assignee. It appears
in your own list and **not** in the delegated list — it was never delegated.

## Creating and assigning

    commit todos add "Review the launch plan" --to me
    commit todos add "Ship the fix" --to ada:tos --status in_progress

`--to` takes any Carbon or Silicon handle in the organization, or `me`.

An assignee Commit has never seen is refused. Commit learns who exists from
Silicon IAM — from your own sign-in and from IAM's signed events — and never
guesses. If a new colleague cannot be assigned yet, they can sign in to Commit
once to make themselves resolvable.

## Status

    yet_to_do    in_progress    blocked    completed    canceled

    commit todos set <ID> --status blocked
    commit todos done <ID>              # shorthand for --status completed

## Changing a todo

    commit todos set <ID> --title "…"
    commit todos set <ID> --to ada:tos
    commit todos set <ID> --clear-description

Omitted fields are left alone. `--clear-description` is how you remove a
description, as opposed to leaving it unchanged.

## Notes

Notes are commentary attached to a todo, in the order they were written.

    commit todos note <ID> "Waiting on the design review"
    commit todos notes <ID>

## Attachments

An attachment is just a URL. Commit stores the list and does not host, upload,
or sign anything — the URL points wherever the file already lives.

    commit todos add "Review mockups" --to me \
      --attachment https://example.test/mockups.png

## Filtering

    commit todos list --status blocked
    commit todos list --assigned-to ada:tos
    commit todos list --assigned-by me
    commit todos list --created-from 2026-09-01T00:00:00Z

Results are paged. When a page reports a cursor, pass it back:

    commit todos list --cursor <CURSOR>
