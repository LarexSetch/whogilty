//! Turns a job into the command of the agent CLI and its output into readable log lines.

use std::fmt::Write as _;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde_json::{json, Map, Value};
use tokio::process::Command;

use crate::api::{Agent, Backend, Job, Task};

/// Name of the backend's MCP server in the agent's configuration.
const MCP_NAME: &str = "tasks";

/// The agent executables.
#[derive(Debug, Clone)]
pub struct Programs {
    pub claude: String,
    pub opencode: String,
}

/// A private folder with the configuration files of one run, removed with the value.
pub struct RunFolder(PathBuf);

impl RunFolder {
    pub fn create() -> anyhow::Result<Self> {
        let path = std::env::temp_dir().join(format!("whogilty-run-{}", uuid::Uuid::new_v4()));
        DirBuilder::new().mode(0o700).create(&path).with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self(path))
    }

    fn write(&self, name: &str, text: &str) -> anyhow::Result<PathBuf> {
        let path = self.0.join(name);
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(text.as_bytes())?;
        Ok(path)
    }
}

impl Drop for RunFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The command to run and the text for its standard input.
///
/// The files of the project in the working directory stay untouched: the configuration is passed next to them.
pub fn command(
    job: &Job,
    backend: &Backend,
    programs: &Programs,
    folder: &RunFolder,
) -> anyhow::Result<(Command, String)> {
    let config = &job.runner;
    if !Path::new(&config.workdir).is_dir() {
        bail!("the working directory {} does not exist on this machine", config.workdir);
    }
    let agents_md = folder.write("AGENTS.md", &config.agents_md)?;
    let headers = json!({ "Authorization": format!("Bearer {}", backend.token()) });
    let prompt = prompt(&job.task);

    let (cmd, stdin) = match config.agent {
        Agent::Claude => {
            let mut settings = object(&config.claude_json).context("claude.json")?;
            // Claude Code takes the MCP servers from another file than the settings.
            let mut servers = match settings.remove("mcpServers") {
                None => Map::new(),
                Some(Value::Object(servers)) => servers,
                Some(_) => bail!("claude.json: mcpServers must be an object"),
            };
            servers.insert(MCP_NAME.into(), json!({ "type": "http", "url": backend.mcp_url(), "headers": headers }));
            let mut cmd = Command::new(&programs.claude);
            cmd.args(["--print", "--verbose", "--output-format", "stream-json"])
                .arg("--settings")
                .arg(folder.write("settings.json", &Value::Object(settings).to_string())?)
                .arg("--mcp-config")
                .arg(folder.write("mcp.json", &json!({ "mcpServers": servers }).to_string())?)
                .arg("--append-system-prompt-file")
                .arg(agents_md)
                .args(["--allowedTools", &format!("mcp__{MCP_NAME}")]);
            (cmd, prompt)
        }
        Agent::Opencode => {
            let mut settings = object(&config.opencode_json).context("opencode.json")?;
            let instructions = settings.entry("instructions").or_insert_with(|| json!([]));
            instructions.as_array_mut().context("opencode.json: instructions must be a list")?.push(json!(agents_md));
            let mcp = settings.entry("mcp").or_insert_with(|| json!({}));
            let mcp = mcp.as_object_mut().context("opencode.json: mcp must be an object")?;
            let servers = mcp.entry("servers").or_insert_with(|| json!({}));
            servers.as_object_mut().context("opencode.json: mcp.servers must be an object")?.insert(
                MCP_NAME.into(),
                json!({ "type": "remote", "url": backend.mcp_url(), "headers": headers, "oauth": false, "codemode": false }),
            );
            let mut cmd = Command::new(&programs.opencode);
            // A shared background server would not see the configuration of this run.
            cmd.args(["run", "--standalone", &prompt])
                .env("OPENCODE_CONFIG_CONTENT", Value::Object(settings).to_string());
            (cmd, String::new())
        }
    };
    let mut cmd = cmd;
    cmd.current_dir(&config.workdir)
        .env_remove("RUNNER_TOKEN")
        // Set when the runner was started from a Claude Code session; the agent is not a part of it.
        .env_remove("CLAUDECODE");
    Ok((cmd, stdin))
}

fn object(text: &str) -> anyhow::Result<Map<String, Value>> {
    serde_json::from_str(text).context("not a JSON object")
}

fn prompt(task: &Task) -> String {
    let mut p = format!("Work on task {}: {}\n", task.id, task.title);
    if !task.description.is_empty() {
        let _ = write!(p, "\n{}\n", task.description);
    }
    if !task.todos.is_empty() {
        p.push_str("\nTodo list:\n");
        for t in &task.todos {
            let _ = writeln!(p, "- [{}] {} (todo id {})", if t.done { "x" } else { " " }, t.title, t.id);
            for line in t.description.lines() {
                let _ = writeln!(p, "      {line}");
            }
        }
    }
    if !task.comments.is_empty() {
        p.push_str("\nComments, oldest first:\n");
        for c in &task.comments {
            let _ = writeln!(p, "[{}] {}", c.author, c.body);
        }
    }
    let _ = write!(
        p,
        "\nThe task is managed with the tools of the `{MCP_NAME}` MCP server; its status is already `progress`.\n\
         - Mark every finished todo item with update_todo.\n\
         - When everything is finished, describe the result with add_comment and call set_task_status with `done`.\n\
         - If you cannot finish, explain why with add_comment and do not change the status.\n\
         Nobody can answer questions during this run."
    );
    p
}

/// A readable form of an output line of the agent; `None` hides the line.
pub fn render(agent: Agent, line: &str) -> Option<String> {
    let event = match agent {
        Agent::Claude => serde_json::from_str::<Value>(line).ok().filter(Value::is_object),
        Agent::Opencode => None,
    };
    let Some(event) = event else {
        return Some(line.into());
    };
    let parts: Vec<String> = match event["type"].as_str() {
        Some("assistant") => event["message"]["content"]
            .as_array()?
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => block["text"].as_str().map(Into::into),
                Some("tool_use") => {
                    let input: String = block["input"].to_string().chars().take(300).collect();
                    Some(format!("> {} {input}", block["name"].as_str().unwrap_or("tool")))
                }
                _ => None,
            })
            .collect(),
        Some("result") if event["is_error"] == true => {
            vec![format!("error: {}", event["result"].as_str().or(event["subtype"].as_str()).unwrap_or("unknown"))]
        }
        _ => vec![],
    };
    (!parts.is_empty()).then(|| parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_claude_events() {
        let event = json!({ "type": "assistant", "message": { "content": [
            { "type": "text", "text": "Hi" }, { "type": "tool_use", "name": "Bash", "input": { "command": "ls" } }
        ] } });
        assert_eq!(render(Agent::Claude, &event.to_string()).unwrap(), "Hi\n> Bash {\"command\":\"ls\"}");
        assert_eq!(render(Agent::Claude, "{\"type\":\"system\"}"), None);
        let failed = json!({ "type": "result", "is_error": true, "result": "no credit" });
        assert_eq!(render(Agent::Claude, &failed.to_string()).unwrap(), "error: no credit");
        assert_eq!(render(Agent::Claude, "plain").unwrap(), "plain");
        assert_eq!(render(Agent::Opencode, "{\"type\":\"system\"}").unwrap(), "{\"type\":\"system\"}");
    }
}
