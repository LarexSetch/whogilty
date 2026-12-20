//! SQLite storage and the rules of projects, tasks, links, runners and runs.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::model::*;

/// A runner that did not call for this long is shown as offline.
const ONLINE_SECS: i64 = 30;
/// A run without a heartbeat for this long is considered lost.
pub const LOST_RUN_SECS: i64 = 60;
/// Only the end of a longer log is kept (characters).
const MAX_LOG_CHARS: i64 = 1_000_000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    archived INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS runners (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL UNIQUE REFERENCES projects(id),
    name TEXT NOT NULL UNIQUE,
    agent TEXT NOT NULL,
    token TEXT NOT NULL UNIQUE,
    workdir TEXT NOT NULL,
    agents_md TEXT NOT NULL,
    claude_json TEXT NOT NULL,
    opencode_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    last_seen INTEGER,
    host TEXT
);
CREATE TABLE IF NOT EXISTS tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('created','detailing','todo','progress','done')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS tasks_project ON tasks(project_id);
CREATE TABLE IF NOT EXISTS todos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    done INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS todos_task ON todos(task_id);
CREATE TABLE IF NOT EXISTS comments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    author TEXT NOT NULL CHECK (author IN ('user','agent')),
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS comments_task ON comments(task_id);
CREATE TABLE IF NOT EXISTS links (
    source_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('causes','depends_on')),
    target_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (source_id, kind, target_id)
);
CREATE INDEX IF NOT EXISTS links_target ON links(target_id);
CREATE TABLE IF NOT EXISTS runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    runner_id INTEGER REFERENCES runners(id) ON DELETE SET NULL,
    status TEXT NOT NULL,
    error TEXT,
    log TEXT NOT NULL DEFAULT '',
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    started_at INTEGER NOT NULL,
    heartbeat_at INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX IF NOT EXISTS runs_task ON runs(task_id);
CREATE INDEX IF NOT EXISTS runs_runner ON runs(runner_id);
";

/// Databases from before projects: a task was assigned to a runner. Every runner becomes a project with the same
/// id and name and keeps its tasks; tasks without a runner go to a project of their own.
const RENAME_OLD: &str = "
ALTER TABLE runners RENAME TO old_runners;
ALTER TABLE tasks RENAME TO old_tasks;
";
const COPY_OLD: &str = "
INSERT INTO projects (id, name, created_at) SELECT id, name, unixepoch() FROM old_runners;
INSERT INTO projects (name, created_at)
    SELECT CASE WHEN EXISTS (SELECT 1 FROM projects WHERE name = 'Default') THEN 'Default (no runner)' ELSE 'Default' END,
           unixepoch()
    WHERE EXISTS (SELECT 1 FROM old_tasks WHERE runner_id IS NULL);
INSERT INTO runners
    (id, project_id, name, agent, token, workdir, agents_md, claude_json, opencode_json, enabled, last_seen, host)
    SELECT id, id, name, agent, token, workdir, agents_md, claude_json, opencode_json, enabled, last_seen, host
    FROM old_runners;
INSERT INTO tasks (id, project_id, title, description, status, created_at, updated_at)
    SELECT id, COALESCE(runner_id, (SELECT max(id) FROM projects)), title, description, status, created_at, updated_at
    FROM old_tasks;
DROP TABLE old_tasks;
DROP TABLE old_runners;
";

#[derive(Debug)]
pub enum Error {
    NotFound(String),
    Invalid(String),
    Conflict(String),
    Db(rusqlite::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound(m) | Error::Invalid(m) | Error::Conflict(m) => f.write_str(m),
            Error::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        // The database holds tokens and agent configurations.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self::init(conn)?)
    }

    pub fn in_memory() -> Result<Self> {
        Ok(Self::init(Connection::open_in_memory()?)?)
    }

    fn init(mut conn: Connection) -> rusqlite::Result<Self> {
        // Both settings let the migration replace a table without changing the rows and tables that refer to it.
        conn.pragma_update(None, "foreign_keys", false)?;
        conn.pragma_update(None, "legacy_alter_table", true)?;
        let tx = conn.transaction()?;
        let old: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'runner_id')",
            [],
            |r| r.get(0),
        )?;
        if old {
            tx.execute_batch(RENAME_OLD)?;
        }
        tx.execute_batch(SCHEMA)?;
        if old {
            tx.execute_batch(COPY_OLD)?;
        }
        tx.commit()?;
        conn.pragma_update(None, "legacy_alter_table", false)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Every multi-statement write runs in a transaction, so a poisoned lock leaves valid data behind.
    fn db(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- projects ----

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let db = self.db();
        let mut st = db.prepare("SELECT * FROM projects ORDER BY name")?;
        let rows = st.query_map([], project_row)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn create_project(&self, name: &str) -> Result<Project> {
        let name = required("name", name)?;
        let db = self.db();
        db.execute("INSERT INTO projects (name, created_at) VALUES (?1, ?2)", params![name, now()])
            .map_err(|e| unique_name(e, "project", name))?;
        project(&db, db.last_insert_rowid())
    }

    pub fn update_project(&self, id: i64, patch: &ProjectPatch) -> Result<Project> {
        let name = patch.name.as_deref().map(|n| required("name", n)).transpose()?;
        let mut db = self.db();
        let tx = db.transaction()?;
        if patch.archived == Some(true) {
            let running: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM runs r JOIN tasks t ON t.id = r.task_id
                                WHERE t.project_id = ?1 AND r.status = 'running')",
                [id],
                |r| r.get(0),
            )?;
            if running {
                return Err(Error::Conflict("a task of the project is running; stop the run first".into()));
            }
        }
        let changed = tx
            .execute(
                "UPDATE projects SET name = COALESCE(?2, name), archived = COALESCE(?3, archived) WHERE id = ?1",
                params![id, name, patch.archived],
            )
            .map_err(|e| unique_name(e, "project", name.unwrap_or_default()))?;
        found(changed, "project", id)?;
        let updated = project(&tx, id)?;
        tx.commit()?;
        Ok(updated)
    }

    // ---- tasks ----

    /// The tasks of one project, or of all.
    pub fn list_tasks(&self, project_id: Option<i64>, status: Option<Status>) -> Result<Vec<TaskSummary>> {
        let db = self.db();
        if let Some(id) = project_id {
            project(&db, id)?;
        }
        let mut st = db.prepare(&format!(
            "{SUMMARY} WHERE (?1 IS NULL OR t.project_id = ?1) AND (?2 IS NULL OR t.status = ?2) ORDER BY t.id"
        ))?;
        let rows = st.query_map(params![project_id, status], summary)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn task(&self, id: i64) -> Result<Task> {
        task(&self.db(), id)
    }

    pub fn task_project(&self, id: i64) -> Result<i64> {
        task_project(&self.db(), id)
    }

    pub fn create_task(&self, project_id: i64, new: NewTask) -> Result<Task> {
        let title = required("title", &new.title)?;
        let mut db = self.db();
        let tx = db.transaction()?;
        if project(&tx, project_id)?.archived {
            return Err(Error::Conflict("the project is archived".into()));
        }
        tx.execute(
            "INSERT INTO tasks (project_id, title, description, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'created', ?4, ?4)",
            params![project_id, title, new.description, now()],
        )?;
        let id = tx.last_insert_rowid();
        insert_todos(&tx, id, &new.todos)?;
        let created = task(&tx, id)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn update_task(&self, id: i64, patch: TaskPatch) -> Result<Task> {
        let title = patch.title.as_deref().map(|t| required("title", t)).transpose()?;
        let mut db = self.db();
        let tx = db.transaction()?;
        touch(&tx, id)?;
        tx.execute(
            "UPDATE tasks SET title = COALESCE(?2, title), description = COALESCE(?3, description),
             status = COALESCE(?4, status) WHERE id = ?1",
            params![id, title, patch.description, patch.status],
        )?;
        let updated = task(&tx, id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn delete_task(&self, id: i64) -> Result<()> {
        found(self.db().execute("DELETE FROM tasks WHERE id = ?1", [id])?, "task", id)
    }

    // ---- todo list ----

    pub fn add_todos(&self, task_id: i64, todos: &[NewTodo]) -> Result<Task> {
        self.change_task(task_id, |db| insert_todos(db, task_id, todos))
    }

    pub fn update_todo(&self, id: i64, patch: TodoPatch) -> Result<Task> {
        let title = patch.title.as_deref().map(|t| required("title", t)).transpose()?;
        self.change_task(self.todo_task(id)?, |db| {
            db.execute(
                "UPDATE todos SET title = COALESCE(?2, title), description = COALESCE(?3, description),
                 done = COALESCE(?4, done) WHERE id = ?1",
                params![id, title, patch.description, patch.done],
            )?;
            Ok(())
        })
    }

    pub fn delete_todo(&self, id: i64) -> Result<Task> {
        self.change_task(self.todo_task(id)?, |db| {
            db.execute("DELETE FROM todos WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// The task of a todo item.
    pub fn todo_task(&self, id: i64) -> Result<i64> {
        self.db()
            .query_row("SELECT task_id FROM todos WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| not_found("todo item", id))
    }

    // ---- comments and links ----

    pub fn add_comment(&self, task_id: i64, author: Author, body: &str) -> Result<Task> {
        let body = required("comment", body)?;
        self.change_task(task_id, |db| insert_comment(db, task_id, author, body))
    }

    pub fn add_link(&self, link: &Link) -> Result<Task> {
        let Link { source_id, kind, target_id } = *link;
        if source_id == target_id {
            return Err(Error::Invalid("a task cannot be linked to itself".into()));
        }
        self.change_task(source_id, |db| {
            if task_project(db, target_id)? != task_project(db, source_id)? {
                return Err(Error::Invalid("only tasks of the same project can be linked".into()));
            }
            if kind == LinkKind::DependsOn {
                let cycle: bool = db.query_row(
                    "WITH RECURSIVE need(id) AS (
                        SELECT ?1 UNION
                        SELECT l.target_id FROM links l JOIN need n ON l.source_id = n.id WHERE l.kind = 'depends_on'
                     ) SELECT EXISTS (SELECT 1 FROM need WHERE id = ?2)",
                    [target_id, source_id],
                    |r| r.get(0),
                )?;
                if cycle {
                    return Err(Error::Conflict(format!("task {target_id} already depends on task {source_id}")));
                }
            }
            db.execute("INSERT OR IGNORE INTO links VALUES (?1, ?2, ?3)", params![source_id, kind, target_id])?;
            Ok(())
        })
    }

    pub fn remove_link(&self, link: &Link) -> Result<Task> {
        self.change_task(link.source_id, |db| {
            db.execute(
                "DELETE FROM links WHERE source_id = ?1 AND kind = ?2 AND target_id = ?3",
                params![link.source_id, link.kind, link.target_id],
            )?;
            Ok(())
        })
    }

    /// Applies a change to the parts of a task in a transaction and returns the task.
    fn change_task(&self, id: i64, change: impl FnOnce(&Connection) -> Result<()>) -> Result<Task> {
        let mut db = self.db();
        let tx = db.transaction()?;
        touch(&tx, id)?;
        change(&tx)?;
        let changed = task(&tx, id)?;
        tx.commit()?;
        Ok(changed)
    }

    // ---- runner configurations ----

    pub fn project_runner(&self, project_id: i64) -> Result<Option<Runner>> {
        let db = self.db();
        project(&db, project_id)?;
        Ok(db.query_row("SELECT * FROM runners WHERE project_id = ?1", [project_id], runner_row).optional()?)
    }

    pub fn runner(&self, id: i64) -> Result<Runner> {
        runner(&self.db(), id)
    }

    /// A project has one runner at most.
    pub fn create_runner(&self, project_id: i64, input: &RunnerInput) -> Result<Runner> {
        let name = check_runner(input)?;
        let db = self.db();
        project(&db, project_id)?;
        let taken: bool =
            db.query_row("SELECT EXISTS (SELECT 1 FROM runners WHERE project_id = ?1)", [project_id], |r| r.get(0))?;
        if taken {
            return Err(Error::Conflict("the project already has a runner".into()));
        }
        db.execute(
            "INSERT INTO runners (project_id, name, agent, token, workdir, agents_md, claude_json, opencode_json, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                project_id, name, input.agent, new_token(), input.workdir.trim(), input.agents_md,
                input.claude_json, input.opencode_json, input.enabled
            ],
        )
        .map_err(|e| unique_name(e, "runner", name))?;
        runner(&db, db.last_insert_rowid())
    }

    pub fn update_runner(&self, id: i64, input: &RunnerInput) -> Result<Runner> {
        let name = check_runner(input)?;
        let db = self.db();
        let changed = db
            .execute(
                "UPDATE runners SET name = ?2, agent = ?3, workdir = ?4, agents_md = ?5, claude_json = ?6,
                 opencode_json = ?7, enabled = ?8 WHERE id = ?1",
                params![
                    id, name, input.agent, input.workdir.trim(), input.agents_md,
                    input.claude_json, input.opencode_json, input.enabled
                ],
            )
            .map_err(|e| unique_name(e, "runner", name))?;
        found(changed, "runner", id)?;
        runner(&db, id)
    }

    /// Replaces the token: a runner process with the old one is refused from now on.
    pub fn rotate_token(&self, id: i64) -> Result<Runner> {
        let db = self.db();
        found(db.execute("UPDATE runners SET token = ?2 WHERE id = ?1", params![id, new_token()])?, "runner", id)?;
        runner(&db, id)
    }

    pub fn delete_runner(&self, id: i64) -> Result<()> {
        let db = self.db();
        if has_running(&db, id)? {
            return Err(Error::Conflict("the runner is working on a task; stop the run first".into()));
        }
        found(db.execute("DELETE FROM runners WHERE id = ?1", [id])?, "runner", id)
    }

    pub fn runner_by_token(&self, token: &str) -> Result<Option<i64>> {
        Ok(self.db().query_row("SELECT id FROM runners WHERE token = ?1", [token], |r| r.get(0)).optional()?)
    }

    // ---- runs ----

    pub fn list_runs(&self, runner_id: i64) -> Result<Vec<Run>> {
        runs(&self.db(), "r.runner_id", runner_id)
    }

    pub fn run(&self, id: i64) -> Result<RunWithLog> {
        self.db()
            .query_row(&format!("{RUN} WHERE r.id = ?1"), [id], |r| {
                Ok(RunWithLog { run: run_row(r)?, log: r.get("log")? })
            })
            .optional()?
            .ok_or_else(|| not_found("run", id))
    }

    pub fn cancel_run(&self, id: i64) -> Result<()> {
        let changed =
            self.db().execute("UPDATE runs SET cancel_requested = 1 WHERE id = ?1 AND status = 'running'", [id])?;
        found(changed, "active run", id)
    }

    pub fn bind_runner(&self, id: i64, host: &str) -> Result<Runner> {
        let db = self.db();
        db.execute("UPDATE runners SET last_seen = ?2, host = ?3 WHERE id = ?1", params![id, now(), host])?;
        runner(&db, id)
    }

    /// Starts the oldest `todo` task of the runner's project whose dependencies are done. A runner has one run at a time.
    pub fn claim(&self, runner_id: i64) -> Result<Option<Job>> {
        let mut db = self.db();
        let tx = db.transaction()?;
        seen(&tx, runner_id)?;
        let config = runner(&tx, runner_id)?;
        let paused = !config.enabled || project(&tx, config.project_id)?.archived;
        let next: Option<i64> = if paused || has_running(&tx, runner_id)? {
            None
        } else {
            tx.query_row(
                "SELECT t.id FROM tasks t WHERE t.status = 'todo' AND t.project_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM links l JOIN tasks d ON d.id = l.target_id
                                 WHERE l.source_id = t.id AND l.kind = 'depends_on' AND d.status <> 'done')
                 AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.task_id = t.id AND r.status = 'running')
                 ORDER BY t.id LIMIT 1",
                [config.project_id],
                |r| r.get(0),
            )
            .optional()?
        };
        let job = match next {
            None => None,
            Some(task_id) => {
                tx.execute(
                    "INSERT INTO runs (task_id, runner_id, status, started_at, heartbeat_at)
                     VALUES (?1, ?2, 'running', ?3, ?3)",
                    [task_id, runner_id, now()],
                )?;
                let run_id = tx.last_insert_rowid();
                tx.execute("UPDATE tasks SET status = 'progress', updated_at = ?2 WHERE id = ?1", [task_id, now()])?;
                Some(Job { run_id, runner: config, task: task(&tx, task_id)? })
            }
        };
        tx.commit()?;
        Ok(job)
    }

    /// Appends to the log, keeps the run alive, and tells whether the agent must stop.
    pub fn heartbeat(&self, runner_id: i64, run_id: i64, chunk: &str) -> Result<bool> {
        let db = self.db();
        seen(&db, runner_id)?;
        let (status, cancel) = own_run(&db, runner_id, run_id)?;
        if status != RunStatus::Running {
            return Ok(true);
        }
        db.execute(
            "UPDATE runs SET heartbeat_at = ?2, log = CASE WHEN ?3 = '' THEN log ELSE substr(log || ?3, -?4) END
             WHERE id = ?1",
            params![run_id, now(), chunk, MAX_LOG_CHARS],
        )?;
        Ok(cancel)
    }

    pub fn finish_run(&self, runner_id: i64, run_id: i64, status: RunStatus, error: Option<&str>) -> Result<()> {
        if status == RunStatus::Running {
            return Err(Error::Invalid("a run cannot finish as running".into()));
        }
        let mut db = self.db();
        let tx = db.transaction()?;
        seen(&tx, runner_id)?;
        let (current, _) = own_run(&tx, runner_id, run_id)?;
        if current == RunStatus::Running {
            finish(&tx, run_id, status, error)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Fails the runs whose runner disappeared.
    pub fn fail_lost_runs(&self, older_than: i64) -> Result<usize> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let lost: Vec<i64> = tx
            .prepare("SELECT id FROM runs WHERE status = 'running' AND heartbeat_at < ?1")?
            .query_map([older_than], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in &lost {
            finish(&tx, *id, RunStatus::Failed, Some("lost contact with the runner"))?;
        }
        tx.commit()?;
        Ok(lost.len())
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Ends a run. The task keeps its status; when it is not done, a comment says what happened.
fn finish(db: &Connection, run_id: i64, status: RunStatus, error: Option<&str>) -> Result<()> {
    db.execute(
        "UPDATE runs SET status = ?2, error = ?3, finished_at = ?4 WHERE id = ?1",
        params![run_id, status, error, now()],
    )?;
    let (task_id, task_status): (i64, Status) = db.query_row(
        "SELECT t.id, t.status FROM runs r JOIN tasks t ON t.id = r.task_id WHERE r.id = ?1",
        [run_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let what = match status {
        RunStatus::Failed => format!("failed: {}", error.unwrap_or("unknown error")),
        RunStatus::Cancelled => "was stopped".into(),
        _ if task_status == Status::Progress => "ended, but the agent did not mark the task as done".into(),
        _ => return Ok(()),
    };
    insert_comment(db, task_id, Author::Agent, &format!("Run {run_id} {what}. Move the task to todo to run it again."))
}

fn own_run(db: &Connection, runner_id: i64, run_id: i64) -> Result<(RunStatus, bool)> {
    db.query_row(
        "SELECT status, cancel_requested FROM runs WHERE id = ?1 AND runner_id = ?2",
        [run_id, runner_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| not_found("run", run_id))
}

fn has_running(db: &Connection, runner_id: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS (SELECT 1 FROM runs WHERE runner_id = ?1 AND status = 'running')",
        [runner_id],
        |r| r.get(0),
    )?)
}

fn seen(db: &Connection, runner_id: i64) -> Result<()> {
    db.execute("UPDATE runners SET last_seen = ?2 WHERE id = ?1", [runner_id, now()])?;
    Ok(())
}

fn insert_todos(db: &Connection, task_id: i64, todos: &[NewTodo]) -> Result<()> {
    for todo in todos {
        db.execute(
            "INSERT INTO todos (task_id, title, description) VALUES (?1, ?2, ?3)",
            params![task_id, required("todo title", &todo.title)?, todo.description],
        )?;
    }
    Ok(())
}

fn insert_comment(db: &Connection, task_id: i64, author: Author, body: &str) -> Result<()> {
    db.execute(
        "INSERT INTO comments (task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![task_id, author, body, now()],
    )?;
    Ok(())
}

/// Marks the task as changed; fails when it does not exist.
fn touch(db: &Connection, id: i64) -> Result<()> {
    found(db.execute("UPDATE tasks SET updated_at = ?2 WHERE id = ?1", [id, now()])?, "task", id)
}

const SUMMARY: &str = "SELECT t.*,
    (SELECT COUNT(*) FROM todos WHERE task_id = t.id) AS todo_total,
    (SELECT COUNT(*) FROM todos WHERE task_id = t.id AND done) AS todo_done,
    (SELECT group_concat(d.id) FROM links l JOIN tasks d ON d.id = l.target_id
     WHERE l.source_id = t.id AND l.kind = 'depends_on' AND d.status <> 'done') AS blocked_by,
    EXISTS (SELECT 1 FROM runs WHERE task_id = t.id AND status = 'running') AS running,
    (SELECT status FROM runs WHERE task_id = t.id ORDER BY id DESC LIMIT 1) AS last_run
    FROM tasks t";

fn summary(r: &Row) -> rusqlite::Result<TaskSummary> {
    let blocked_by: Option<String> = r.get("blocked_by")?;
    Ok(TaskSummary {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        status: r.get("status")?,
        todo_total: r.get("todo_total")?,
        todo_done: r.get("todo_done")?,
        blocked_by: blocked_by.iter().flat_map(|s| s.split(',')).filter_map(|s| s.parse().ok()).collect(),
        running: r.get("running")?,
        last_run: r.get("last_run")?,
    })
}

fn project(db: &Connection, id: i64) -> Result<Project> {
    db.query_row("SELECT * FROM projects WHERE id = ?1", [id], project_row)
        .optional()?
        .ok_or_else(|| not_found("project", id))
}

fn project_row(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get("id")?,
        name: r.get("name")?,
        archived: r.get("archived")?,
        created_at: r.get("created_at")?,
    })
}

fn task_project(db: &Connection, id: i64) -> Result<i64> {
    db.query_row("SELECT project_id FROM tasks WHERE id = ?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| not_found("task", id))
}

fn summary_of(db: &Connection, id: i64) -> Result<TaskSummary> {
    db.query_row(&format!("{SUMMARY} WHERE t.id = ?1"), [id], summary)
        .optional()?
        .ok_or_else(|| not_found("task", id))
}

fn task(db: &Connection, id: i64) -> Result<Task> {
    let summary = summary_of(db, id)?;
    let (description, created_at, updated_at) =
        db.query_row("SELECT description, created_at, updated_at FROM tasks WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let todos = db
        .prepare("SELECT id, title, description, done FROM todos WHERE task_id = ?1 ORDER BY id")?
        .query_map([id], |r| {
            Ok(Todo { id: r.get(0)?, title: r.get(1)?, description: r.get(2)?, done: r.get(3)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let comments = db
        .prepare("SELECT id, author, body, created_at FROM comments WHERE task_id = ?1 ORDER BY id")?
        .query_map([id], |r| {
            Ok(Comment { id: r.get(0)?, author: r.get(1)?, body: r.get(2)?, created_at: r.get(3)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let links = db
        .prepare(
            "SELECT source_id, kind, target_id FROM links WHERE source_id = ?1 OR target_id = ?1
             ORDER BY kind, source_id, target_id",
        )?
        .query_map([id], |r| Ok(Link { source_id: r.get(0)?, kind: r.get(1)?, target_id: r.get(2)? }))?
        .collect::<rusqlite::Result<_>>()?;
    let runs = runs(db, "r.task_id", id)?;
    Ok(Task { summary, description, created_at, updated_at, todos, comments, links, runs })
}

const RUN: &str = "SELECT r.*, t.title AS task_title FROM runs r JOIN tasks t ON t.id = r.task_id";

/// The newest runs where `column` has the value `id`.
fn runs(db: &Connection, column: &str, id: i64) -> Result<Vec<Run>> {
    let mut st = db.prepare(&format!("{RUN} WHERE {column} = ?1 ORDER BY r.id DESC LIMIT 50"))?;
    let rows = st.query_map([id], run_row)?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn run_row(r: &Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get("id")?,
        task_id: r.get("task_id")?,
        task_title: r.get("task_title")?,
        runner_id: r.get("runner_id")?,
        status: r.get("status")?,
        error: r.get("error")?,
        cancel_requested: r.get("cancel_requested")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
    })
}

fn runner(db: &Connection, id: i64) -> Result<Runner> {
    db.query_row("SELECT * FROM runners WHERE id = ?1", [id], runner_row)
        .optional()?
        .ok_or_else(|| not_found("runner", id))
}

fn runner_row(r: &Row) -> rusqlite::Result<Runner> {
    let last_seen: Option<i64> = r.get("last_seen")?;
    Ok(Runner {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        name: r.get("name")?,
        agent: r.get("agent")?,
        token: r.get("token")?,
        workdir: r.get("workdir")?,
        agents_md: r.get("agents_md")?,
        claude_json: r.get("claude_json")?,
        opencode_json: r.get("opencode_json")?,
        enabled: r.get("enabled")?,
        online: last_seen.is_some_and(|t| now() - t <= ONLINE_SECS),
        last_seen,
        host: r.get("host")?,
    })
}

/// Validates a configuration and returns its trimmed name.
fn check_runner(input: &RunnerInput) -> Result<&str> {
    let name = required("name", &input.name)?;
    if !input.workdir.trim().starts_with('/') {
        return Err(Error::Invalid("workdir must be an absolute path on the runner's machine".into()));
    }
    for (file, text) in [("claude.json", &input.claude_json), ("opencode.json", &input.opencode_json)] {
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text)
            .map_err(|e| Error::Invalid(format!("{file} is not a valid JSON object: {e}")))?;
    }
    Ok(name)
}

fn unique_name(e: rusqlite::Error, what: &str, name: &str) -> Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ConstraintViolation) => {
            Error::Conflict(format!("a {what} named \"{name}\" already exists"))
        }
        _ => e.into(),
    }
}

fn new_token() -> String {
    format!("whr_{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn required<'a>(field: &str, value: &'a str) -> Result<&'a str> {
    match value.trim() {
        "" => Err(Error::Invalid(format!("{field} must not be empty"))),
        v => Ok(v),
    }
}

fn not_found(what: &str, id: i64) -> Error {
    Error::NotFound(format!("{what} {id} not found"))
}

fn found(changed: usize, what: &str, id: i64) -> Result<()> {
    if changed == 0 { Err(not_found(what, id)) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tables as they were before projects, with data.
    const OLD: &str = "
    CREATE TABLE runners (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, agent TEXT NOT NULL,
        token TEXT NOT NULL UNIQUE, workdir TEXT NOT NULL, agents_md TEXT NOT NULL, claude_json TEXT NOT NULL,
        opencode_json TEXT NOT NULL, enabled INTEGER NOT NULL, last_seen INTEGER, host TEXT);
    CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT NOT NULL,
        status TEXT NOT NULL, runner_id INTEGER REFERENCES runners(id) ON DELETE SET NULL,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
    CREATE TABLE todos (id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, title TEXT NOT NULL,
        description TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE comments (id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, author TEXT NOT NULL, body TEXT NOT NULL,
        created_at INTEGER NOT NULL);
    CREATE TABLE links (source_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, kind TEXT NOT NULL,
        target_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, PRIMARY KEY (source_id, kind, target_id));
    CREATE TABLE runs (id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        runner_id INTEGER REFERENCES runners(id) ON DELETE SET NULL, status TEXT NOT NULL, error TEXT,
        log TEXT NOT NULL DEFAULT '', cancel_requested INTEGER NOT NULL DEFAULT 0, started_at INTEGER NOT NULL,
        heartbeat_at INTEGER NOT NULL, finished_at INTEGER);
    INSERT INTO runners VALUES (2, 'Default', 'claude', 'tok', '/w', '', '{}', '{}', 1, NULL, NULL);
    INSERT INTO tasks VALUES (1, 'free', 'd', 'created', NULL, 1, 2), (4, 'own', 'd', 'progress', 2, 1, 2);
    INSERT INTO todos (task_id, title, description) VALUES (4, 't', '');
    INSERT INTO comments (task_id, author, body, created_at) VALUES (4, 'user', 'c', 1);
    INSERT INTO links VALUES (4, 'depends_on', 1);
    INSERT INTO runs (task_id, runner_id, status, started_at, heartbeat_at) VALUES (4, 2, 'running', 1, 1);
    ";

    #[test]
    fn old_database_gets_projects() {
        let dir = std::env::temp_dir().join(format!("whogilty-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tasks.db");
        Connection::open(&path).unwrap().execute_batch(OLD).unwrap();
        // The second start finds the new tables.
        drop(Store::open(&path).unwrap());
        let store = Store::open(&path).unwrap();

        let names: Vec<_> = store.list_projects().unwrap().into_iter().map(|p| (p.id, p.name)).collect();
        assert_eq!(names, [(2, "Default".to_string()), (3, "Default (no runner)".to_string())]);
        assert_eq!(store.project_runner(2).unwrap().unwrap().token, "tok");
        assert!(store.project_runner(3).unwrap().is_none());
        assert_eq!(store.task_project(1).unwrap(), 3);
        let own = store.task(4).unwrap();
        assert_eq!((own.summary.project_id, own.updated_at, own.summary.running), (2, 2, true));
        assert_eq!((own.todos.len(), own.comments.len(), own.links.len(), own.runs.len()), (1, 1, 1, 1));
        assert_eq!((own.runs[0].runner_id, own.summary.blocked_by), (Some(2), vec![1]));

        // The other tables refer to the new ones.
        store.finish_run(2, 1, RunStatus::Succeeded, None).unwrap();
        store.delete_runner(2).unwrap();
        assert_eq!(store.run(1).unwrap().run.runner_id, None);
        store.delete_task(4).unwrap();
        assert!(store.run(1).is_err());
        let broken: i64 =
            store.db().query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
