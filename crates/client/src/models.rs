//! Wire types for Silicon Commit's public API.
//!
//! These mirror the JSON the service actually sends and accepts. Fields the
//! service treats as opaque — cursors, keys, identifiers — stay strings here
//! rather than being reinterpreted.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Whether a principal is a Carbon or a Silicon.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    /// A human account.
    Carbon,
    /// An agent account.
    Silicon,
}

/// A public reference to a Carbon or Silicon.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ActorRef {
    /// Principal kind.
    #[serde(rename = "type")]
    pub actor_type: ActorType,
    /// Stable public IAM handle.
    pub id: String,
}

/// A todo's lifecycle state.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    /// Work is finished.
    Completed,
    /// Work was intentionally abandoned.
    Canceled,
    /// Work has started.
    InProgress,
    /// Work cannot progress without intervention.
    Blocked,
    /// Work has not started.
    #[default]
    YetToDo,
}

impl TodoStatus {
    /// Returns the wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Canceled => "canceled",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::YetToDo => "yet_to_do",
        }
    }

    /// Every status, in the order the CLI lists them.
    #[must_use]
    pub const fn all() -> [Self; 5] {
        [
            Self::YetToDo,
            Self::InProgress,
            Self::Blocked,
            Self::Completed,
            Self::Canceled,
        ]
    }
}

impl std::str::FromStr for TodoStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "completed" => Ok(Self::Completed),
            "canceled" => Ok(Self::Canceled),
            "in_progress" => Ok(Self::InProgress),
            "blocked" => Ok(Self::Blocked),
            "yet_to_do" => Ok(Self::YetToDo),
            other => Err(format!(
                "unknown status `{other}`; expected one of yet_to_do, in_progress, blocked, completed, canceled"
            )),
        }
    }
}

impl std::fmt::Display for TodoStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Which slice of the todo list to return.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoView {
    /// Work assigned to the caller, including work they assigned themselves.
    #[default]
    AssignedToMe,
    /// Work the caller assigned to somebody else.
    DelegatedByMe,
    /// Every todo visible in the organization.
    All,
}

impl TodoView {
    /// Returns the wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AssignedToMe => "assigned_to_me",
            Self::DelegatedByMe => "delegated_by_me",
            Self::All => "all",
        }
    }
}

impl std::str::FromStr for TodoView {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "assigned_to_me" | "mine" => Ok(Self::AssignedToMe),
            "delegated_by_me" | "delegated" => Ok(Self::DelegatedByMe),
            "all" => Ok(Self::All),
            other => Err(format!(
                "unknown view `{other}`; expected assigned_to_me, delegated_by_me, or all"
            )),
        }
    }
}

impl std::fmt::Display for TodoView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One todo.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Todo {
    /// Resource UUID.
    pub id: Uuid,
    /// Owning public organization handle.
    pub org_id: String,
    /// Title.
    pub title: String,
    /// Optional description.
    pub description: Option<String>,
    /// Public handle of the assignee.
    pub assigned_to: String,
    /// Who assigned it.
    pub assigned_by: ActorRef,
    /// Lifecycle state.
    pub status: TodoStatus,
    /// Attachment URLs.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl Todo {
    /// Reports whether this todo was delegated rather than self-assigned.
    #[must_use]
    pub fn is_delegated(&self) -> bool {
        self.assigned_by.id != self.assigned_to
    }
}

/// A note attached to a todo.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TodoNote {
    /// Note UUID.
    pub id: Uuid,
    /// Note body.
    pub body: String,
    /// Who wrote it.
    pub author: ActorRef,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// A new todo.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TodoCreate {
    /// Title.
    pub title: String,
    /// Optional description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Public handle of the assignee.
    pub assigned_to: String,
    /// Initial lifecycle state.
    pub status: TodoStatus,
    /// Attachment URLs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

/// A partial todo update.
///
/// An omitted field is left alone. `description` distinguishes "leave it" from
/// "clear it": see [`TodoPatch::clear_description`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct TodoPatch {
    /// Replacement title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Replacement description, or an explicit null to clear it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<Option<String>>,
    /// Replacement assignee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assigned_to: Option<String>,
    /// Replacement status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TodoStatus>,
    /// Replacement attachment list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
}

impl TodoPatch {
    /// Clears the description rather than leaving it unchanged.
    #[must_use]
    pub fn clear_description(mut self) -> Self {
        self.description = Some(None);
        self
    }

    /// Reports whether the patch would change nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.assigned_to.is_none()
            && self.status.is_none()
            && self.attachments.is_none()
    }
}

/// Filters for listing todos.
#[derive(Clone, Debug, Default)]
pub struct TodoQuery {
    /// Which slice to return.
    pub view: TodoView,
    /// Exact status filter.
    pub status: Option<TodoStatus>,
    /// Assignee filter.
    pub assigned_to: Option<String>,
    /// Assigner filter.
    pub assigned_by: Option<String>,
    /// Inclusive lower bound on creation time, RFC 3339.
    pub created_from: Option<String>,
    /// Inclusive upper bound on creation time, RFC 3339.
    pub created_to: Option<String>,
    /// Opaque cursor from a previous page.
    pub cursor: Option<String>,
    /// Page size.
    pub limit: Option<u16>,
}

impl TodoQuery {
    pub(crate) fn to_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = vec![("view", self.view.as_str().to_owned())];
        if let Some(status) = self.status {
            pairs.push(("status", status.as_str().to_owned()));
        }
        for (name, value) in [
            ("assigned_to", self.assigned_to.as_ref()),
            ("assigned_by", self.assigned_by.as_ref()),
            ("created_from", self.created_from.as_ref()),
            ("created_to", self.created_to.as_ref()),
            ("cursor", self.cursor.as_ref()),
        ] {
            if let Some(value) = value {
                pairs.push((name, value.clone()));
            }
        }
        if let Some(limit) = self.limit {
            pairs.push(("limit", limit.to_string()));
        }
        pairs
    }
}

/// A project's lifecycle state.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    /// Finished through the completion operation.
    Completed,
    /// Cannot progress without intervention.
    Blocked,
    /// Intentionally abandoned.
    Canceled,
    /// Under way.
    InProgress,
    /// Not started.
    #[default]
    YetToStart,
}

impl ProjectStatus {
    /// Returns the wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Blocked => "blocked",
            Self::Canceled => "canceled",
            Self::InProgress => "in_progress",
            Self::YetToStart => "yet_to_start",
        }
    }

    /// Every status, in the order the CLI lists them.
    #[must_use]
    pub const fn all() -> [Self; 5] {
        [
            Self::YetToStart,
            Self::InProgress,
            Self::Blocked,
            Self::Completed,
            Self::Canceled,
        ]
    }
}

impl std::str::FromStr for ProjectStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "completed" => Ok(Self::Completed),
            "blocked" => Ok(Self::Blocked),
            "canceled" => Ok(Self::Canceled),
            "in_progress" => Ok(Self::InProgress),
            "yet_to_start" => Ok(Self::YetToStart),
            other => Err(format!(
                "unknown status `{other}`; expected one of yet_to_start, in_progress, blocked, completed, canceled"
            )),
        }
    }
}

impl std::fmt::Display for ProjectStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One project.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Project {
    /// Resource UUID.
    pub id: Uuid,
    /// Owning public organization handle.
    pub org_id: String,
    /// Display name.
    pub name: String,
    /// Slug derived from the creation name.
    pub slug: String,
    /// Immutable `project_id:sid:dt` UID.
    pub uid: String,
    /// Lifecycle state.
    pub status: ProjectStatus,
    /// Participating Silicon handles.
    #[serde(default)]
    pub silicon_ids: Vec<String>,
    /// The Silicon that created the project.
    pub created_by: ActorRef,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// A new project.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectCreate {
    /// Display name; its slug becomes the project ID.
    pub name: String,
    /// Initial state.
    pub status: ProjectStatus,
    /// Additional participating Silicon handles.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub silicon_ids: Vec<String>,
}

/// A partial project update.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectPatch {
    /// Replacement name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Replacement status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ProjectStatus>,
    /// Replacement participant list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silicon_ids: Option<Vec<String>>,
}

impl ProjectPatch {
    /// Reports whether the patch would change nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.name.is_none() && self.status.is_none() && self.silicon_ids.is_none()
    }
}

/// A project's Markdown diary.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Diary {
    /// Markdown body.
    pub body: String,
    /// Version for optimistic concurrency; send it back as `If-Match`.
    pub version: i64,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// A project task or subtask.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProjectTask {
    /// Task UUID.
    pub id: Uuid,
    /// Parent task, when this is a subtask.
    pub parent_task_id: Option<Uuid>,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
    /// Lifecycle state.
    pub status: TodoStatus,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// A new project task.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectTaskCreate {
    /// Title.
    pub title: String,
    /// Optional description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Initial state.
    pub status: TodoStatus,
    /// Parent task, to create a subtask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<Uuid>,
}

/// A partial task update.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectTaskPatch {
    /// Replacement title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Replacement description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<Option<String>>,
    /// Replacement status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TodoStatus>,
}

/// A blocker, update, or completion entry on a project.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectEntryCreate {
    /// Title.
    pub title: String,
    /// Description.
    pub description: String,
}

/// One page of results.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Page<T> {
    /// The items, newest first.
    pub items: Vec<T>,
    /// Cursor for the next page, or `null` at the end.
    pub next_cursor: Option<String>,
}

/// An issued application session.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Session {
    /// Opaque access token.
    pub access_token: String,
    /// Opaque refresh token.
    pub refresh_token: String,
    /// Seconds until the access token expires.
    pub expires_in: i64,
    /// Granted scopes.
    pub scope: String,
    /// The authenticated actor.
    pub actor: ActorRef,
    /// Owning public organization handle.
    pub org_id: String,
}

/// The caller's own identity and authority.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Identity {
    /// The authenticated actor.
    pub actor: ActorRef,
    /// Public organization handle.
    pub org_id: String,
    /// IAM membership UUID.
    pub membership_id: Uuid,
    /// `owner`, `admin`, or `member`.
    pub org_role: String,
    /// Granted IAM capabilities.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// A subscription's scope of interest.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationScope {
    /// Every change, including title and description edits.
    AnyUpdate,
    /// Only status transitions.
    StatusUpdates,
    /// Only the listed statuses.
    SpecificStatuses,
}

impl NotificationScope {
    /// Returns the wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AnyUpdate => "any_update",
            Self::StatusUpdates => "status_updates",
            Self::SpecificStatuses => "specific_statuses",
        }
    }
}

impl std::str::FromStr for NotificationScope {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "any_update" | "any" => Ok(Self::AnyUpdate),
            "status_updates" | "status" => Ok(Self::StatusUpdates),
            "specific_statuses" | "specific" => Ok(Self::SpecificStatuses),
            other => Err(format!(
                "unknown scope `{other}`; expected any_update, status_updates, or specific_statuses"
            )),
        }
    }
}

impl std::fmt::Display for NotificationScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One subscription rule.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NotificationRule {
    /// What to be told about.
    pub scope: NotificationScope,
    /// Statuses of interest, when the scope is `specific_statuses`.
    #[serde(default)]
    pub statuses: Vec<TodoStatus>,
}

/// A principal's webhook endpoint and list-wide subscription.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NotificationSettings {
    /// Endpoint Commit posts to, if configured.
    pub webhook_url: Option<String>,
    /// List-wide subscription, if any.
    pub todo_list_subscription: Option<NotificationRule>,
    /// Version for optimistic concurrency; send it back as `If-Match`.
    pub version: i64,
}

/// A replacement for a principal's notification settings.
#[derive(Clone, Debug, Default, Serialize)]
pub struct NotificationSettingsUpdate {
    /// Endpoint to post to, or null to remove it.
    pub webhook_url: Option<String>,
    /// List-wide subscription, or null to unsubscribe.
    pub todo_list_subscription: Option<NotificationRule>,
}

/// A subscription attached to one todo.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TodoSubscription {
    /// The rule, if the caller is subscribed.
    pub subscription: Option<NotificationRule>,
    /// Version for optimistic concurrency.
    pub version: i64,
}

/// A Commit testing environment.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TestingEnvironment {
    /// Environment UUID, which the CLI accepts as `--test`.
    pub environment_id: Uuid,
    /// Owning public organization handle.
    pub org_id: String,
    /// Name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Paired IAM testing environment.
    pub iam_environment_id: Uuid,
    /// Application ID inside that IAM environment.
    pub iam_app_id: String,
    /// `active` or `deleted`.
    pub status: String,
    /// Increments on every lifecycle change.
    pub version: i64,
    /// Creating actor's public handle.
    pub creator_actor_id: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last accepted request inside the environment.
    #[serde(with = "time::serde::rfc3339")]
    pub last_activity_at: OffsetDateTime,
    /// When it was deleted, if it was.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub deleted_at: Option<OffsetDateTime>,
    /// Deadline after which a deleted environment is destroyed.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub purge_after: Option<OffsetDateTime>,
}

/// A newly created environment, with its one-time root key.
#[derive(Clone, Debug, Deserialize)]
pub struct TestingEnvironmentWithKey {
    /// The environment.
    #[serde(flatten)]
    pub environment: TestingEnvironment,
    /// The 32-character root key.
    pub key: String,
}

/// A root key on its own.
#[derive(Clone, Debug, Deserialize)]
pub struct TestingKey {
    /// The 32-character root key.
    pub key: String,
}

/// A new testing environment.
#[derive(Clone, Debug, Serialize)]
pub struct TestingEnvironmentCreate {
    /// Name.
    pub name: String,
    /// Optional description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The IAM testing environment to pair with.
    pub iam_environment_id: Uuid,
    /// The Commit application ID inside that IAM environment.
    pub iam_app_id: String,
    /// That IAM environment's 32-character key.
    pub iam_environment_key: String,
    /// The application secret issued inside that IAM environment.
    pub iam_app_secret: String,
    /// Optional webhook signing secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iam_webhook_secret: Option<String>,
    /// Key version bound to the webhook secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iam_webhook_key_version: Option<i64>,
}

/// The result of a mutation that creates a resource.
#[derive(Clone, Debug, Deserialize)]
pub struct Created {
    /// The new resource's UUID.
    pub id: Uuid,
}
