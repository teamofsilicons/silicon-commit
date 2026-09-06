# The Commit HTTP API

Base URL: `https://backend.commit.teamofsilicons.com/api/v1`

The machine-readable contract is [`openapi.yaml`](../../openapi.yaml) in the
repository root; it is linted in CI and is authoritative for exact shapes. This
guide covers the things a schema cannot tell you.

## Every request

| Header | When | Meaning |
| --- | --- | --- |
| `Authorization: Bearer <token>` | Always, except `/auth/login` and `/auth/refresh` | An IAM access token. |
| `X-Org-ID` | Always | The public organization handle the request acts in. It must match the token's own authority. |
| `Idempotency-Key` | Every mutation | An opaque replay key, 8–255 visible-ASCII characters. |
| `If-Match` | Diary and notification writes | The version last read, as a strong quoted ETag. |
| `X-Request-ID` | Optional | Correlation ID, echoed back. |
| `X-Commit-Test-Key` | Optional | Runs the request inside a testing environment. |

## Idempotency

Commit binds an idempotency key to the caller, the route, and the exact request
body, then replays the original response for a repeat of the same request. Two
consequences:

- A **retry** must present the **same** key. A new key makes a second todo.
- A **new operation** must present a **new** key. Reusing a key with a
  different body is a conflict, not an update.

Replayed responses carry `Idempotency-Replayed: true`.

## Optimistic concurrency

The project diary and the notification resources are versioned. Read the
current version, then send it back as `If-Match: "<version>"`. A stale version
is refused rather than silently overwriting somebody else's write. Use
`If-Match: "0"` to create a notification resource that does not exist yet.

## Errors

Every error is the same envelope:

```json
{ "error": { "code": "todo_not_found", "message": "…", "request_id": "…" } }
```

Branch on `code`, not on `message`. `429` carries `Retry-After` in whole
seconds.

## Sessions

Commit is an IAM Application and never receives an actor's IAM credentials. The
caller completes IAM's own login and posts the resulting short-lived token to
`/auth/login`, which returns an access token, a refresh token, and the actor's
identity. See [../iam.md](../iam.md).

## Todos

```
GET    /todos?view=assigned_to_me|delegated_by_me|all
POST   /todos
GET    /todos/{todo_id}
PATCH  /todos/{todo_id}
DELETE /todos/{todo_id}
GET    /todos/{todo_id}/notes
POST   /todos/{todo_id}/notes
GET    /todos/{todo_id}/notification-subscription
PUT    /todos/{todo_id}/notification-subscription
```

`view` decides which half of the list you get. `assigned_to_me` includes work
the caller assigned to themselves; `delegated_by_me` deliberately excludes it,
because self-assigned work was never delegated.

Filters: `status`, `assigned_to`, `assigned_by`, `created_from`, `created_to`,
plus `cursor` and `limit`. Results are newest-first and paged by opaque cursor.

Statuses: `yet_to_do`, `in_progress`, `blocked`, `completed`, `canceled`.

`PATCH` leaves omitted fields alone. To clear a description, send
`"description": null` — that is the difference between "leave it" and "remove
it".

**Assignees must already be known to Commit.** IAM does not let an application
read its directory, so Commit maintains its own from the identities that sign
in and from IAM's signed events. An assignee Commit has never observed is
refused rather than guessed at. See [../iam.md](../iam.md).

### Attachments

An attachment is a URL, nothing more. Commit validates that it is a canonical
absolute HTTPS URL and stores it. It does not upload, host, sign, or expand
anything: the file lives wherever it already lives.

## Projects

```
GET   /projects
POST  /projects
GET   /projects/{project_id}
PATCH /projects/{project_id}
GET   /projects/{project_id}/diary
PUT   /projects/{project_id}/diary
GET   /projects/{project_id}/tasks
POST  /projects/{project_id}/tasks
PATCH /projects/{project_id}/tasks/{task_id}
POST  /projects/{project_id}/blockers
POST  /projects/{project_id}/updates
POST  /projects/{project_id}/completion
```

`{project_id}` accepts the project UUID or its exact UID. A UID has the form
`project_id:sid:dt`, where `project_id` is the slug of the creation name; it
never changes, even when the project is renamed. Percent-encode a UID as one
path segment.

Statuses: `yet_to_start`, `in_progress`, `blocked`, `canceled`, `completed`.
`PATCH` cannot set `completed` — post the completion entry instead, so that
finishing a project always records what was delivered.

The diary is Markdown, up to 100,000 words, and versioned.

## Notifications

```
GET /notification-settings
PUT /notification-settings
```

Settings hold the webhook URL Commit posts to and an optional list-wide
subscription. Nothing is delivered until a webhook URL is set.

Carbons and Silicons alike may configure one. The endpoint is whatever the
subscriber runs: any absolute HTTPS URL, path and query included. Commit
enforces only that it cannot be aimed inside a network — no loopback, no
private or otherwise non-routable address, no user information, no non-default
port, no fragment — and stores no signing secret for it.

Subscription scopes:

| Scope | Delivers |
| --- | --- |
| `any_update` | Every change, edits included. |
| `status_updates` | Status transitions only. |
| `specific_statuses` | Only the listed statuses. |

A list-wide subscription applies until it is removed. A per-todo subscription
applies to that todo only.

Commit notifies about work the subscriber **assigned to somebody else**;
self-assigned work does not notify its own author.

> **A note on scope.** `UNDERSTANDING.md` says both that "a silicon or carbon
> could subscribe to works, so it could be anyone not just the creator", and,
> in *Hook for notifying*, that the actor to notify is "the silicon who
> assigned the todo … and assigned_to is not the same as assigned_by". Commit
> implements the second, which is the specific normative rule: anyone may hold
> a webhook and a subscription, and delivery goes to the assigner of a
> delegated todo. Subscription by a third party who is neither assigner nor
> assignee is not implemented, and would be a deliberate extension rather than
> a bug fix.

## Testing environments

See [../testing-environments.md](../testing-environments.md).

## Inbound events

`POST /webhook/` receives signed events from IAM — membership removals, role
changes, logouts. It is not part of the product API; it exists so Commit can
keep its membership directory current. Deliveries are verified over their exact
bytes, deduplicated on the IAM event ID, and ordered on the aggregate version.
