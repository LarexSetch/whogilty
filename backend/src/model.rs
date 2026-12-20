//! Data types shared by the store, the REST API and the MCP tools.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};

/// An enum stored in SQLite and sent in JSON as the same text.
macro_rules! text_enum {
    ($name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $text)] $variant),+ }

        impl $name {
            pub const ALL: &'static [&'static str] = &[$($text),+];
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(FromSqlError::InvalidType),
                }
            }
        }
    };
}

text_enum!(Status {
    Created = "created",
    Detailing = "detailing",
    Todo = "todo",
    Progress = "progress",
    Done = "done",
});
text_enum!(LinkKind { Causes = "causes", DependsOn = "depends_on" });
text_enum!(Author { User = "user", Agent = "agent" });
text_enum!(AgentKind { Claude = "claude", Opencode = "opencode" });
text_enum!(RunStatus {
    Running = "running",
    Succeeded = "succeeded",
    Failed = "failed",
    Cancelled = "cancelled",
});

/// Separates tasks; has at most one runner. It is never deleted, only archived.
#[derive(Debug, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub archived: bool,
    pub created_at: i64,
}

#[derive(Debug, Serialize)]
pub struct TaskSummary {
    pub id: i64,
    pub project_id: i64,
    pub title: String,
    pub status: Status,
    pub todo_total: i64,
    pub todo_done: i64,
    /// Tasks this one depends on that are not done yet.
    pub blocked_by: Vec<i64>,
    pub running: bool,
    /// Status of the newest run.
    pub last_run: Option<RunStatus>,
}

#[derive(Debug, Serialize)]
pub struct Task {
    #[serde(flatten)]
    pub summary: TaskSummary,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub todos: Vec<Todo>,
    pub comments: Vec<Comment>,
    pub links: Vec<Link>,
    pub runs: Vec<Run>,
}

#[derive(Debug, Serialize)]
pub struct Todo {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub done: bool,
}

#[derive(Debug, Serialize)]
pub struct Comment {
    pub id: i64,
    pub author: Author,
    pub body: String,
    pub created_at: i64,
}

/// `source_id` causes / depends on `target_id`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Link {
    pub source_id: i64,
    pub kind: LinkKind,
    pub target_id: i64,
}

#[derive(Debug, Serialize)]
pub struct Run {
    pub id: i64,
    pub task_id: i64,
    pub task_title: String,
    pub runner_id: Option<i64>,
    pub status: RunStatus,
    pub error: Option<String>,
    pub cancel_requested: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct RunWithLog {
    #[serde(flatten)]
    pub run: Run,
    pub log: String,
}

/// The runner configuration of a project. The runner process binds to it with `token`.
#[derive(Debug, Serialize)]
pub struct Runner {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub agent: AgentKind,
    pub token: String,
    pub workdir: String,
    pub agents_md: String,
    pub claude_json: String,
    pub opencode_json: String,
    pub enabled: bool,
    pub online: bool,
    pub last_seen: Option<i64>,
    pub host: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub archived: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTodo {
    pub title: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTask {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub todos: Vec<NewTodo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<Status>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TodoPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub done: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerInput {
    pub name: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub workdir: String,
    #[serde(default)]
    pub agents_md: String,
    #[serde(default = "empty_json")]
    pub claude_json: String,
    #[serde(default = "empty_json")]
    pub opencode_json: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// What a runner gets when it claims a task.
#[derive(Debug, Serialize)]
pub struct Job {
    pub run_id: i64,
    pub runner: Runner,
    pub task: Task,
}

fn empty_json() -> String {
    "{}".into()
}

fn yes() -> bool {
    true
}
