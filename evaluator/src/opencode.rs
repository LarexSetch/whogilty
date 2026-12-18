//! OpenCode: its config, command line and `--format json` output.
//!
//! NOT VERIFIED: written from the documentation and the source of OpenCode 2, never run with a real OpenCode.
//! What is left to check is in docs/evaluation-runner.md.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::agent::{in_worktree, Order, Role};
use crate::run_log::{position, text, RunEnd, RunLog, SERVER};

const PREFIX: &str = "whogilty_";

pub fn command(program: &Path, order: &Order<'_>) -> Result<Command> {
    let config = serde_json::to_vec_pretty(&config(order)?)?;
    std::fs::write(order.config_dir.join("opencode.json"), config)?;
    let mut command = in_worktree(program, order.worktree, order.env);
    // In place of the global config of the user.
    command.env("OPENCODE_CONFIG_DIR", order.config_dir);
    // Without a global AGENTS.md, OpenCode would read the CLAUDE.md and the skills of the user.
    command.env("OPENCODE_DISABLE_CLAUDE_CODE", "1");
    // A server of its own: a shared one would have the config of the user.
    command.args(["run", "--standalone", "--format", "json"]);
    if let Some(model) = order.model {
        command.args(["--model", model]);
    }
    Ok(command)
}

/// The last matching rule wins. Without `--auto`, a run refuses what would ask.
fn config(order: &Order<'_>) -> Result<Value> {
    let rule = |action: &str, resource: &str, effect: &str| {
        json!({"action": action, "resource": resource, "effect": effect})
    };
    if order.role == Role::Critic {
        return Ok(json!({"update": "disable", "permissions": [rule("*", "*", "deny")], "mcp": {"servers": {}}}));
    }
    if order.role == Role::Optimizer {
        let mut permissions = vec![rule("*", "*", "deny")];
        permissions.extend(["read", "glob", "grep"].map(|action| rule(action, "*", "allow")));
        permissions.extend(["*.env", "*.env.*"].map(|file| rule("read", file, "deny")));
        // Denied last, so that no rule above opens the rest of the host.
        permissions.push(rule("external_directory", "*", "deny"));
        return Ok(json!({"update": "disable", "permissions": permissions, "mcp": {"servers": {}}}));
    }
    let mut permissions = vec![rule("*", "*", "ask")];
    for action in ["read", "edit", "glob", "grep", "skill", "subagent"] {
        permissions.push(rule(action, "*", "allow"));
    }
    permissions.extend(["*.env", "*.env.*"].map(|file| rule("read", file, "ask")));
    permissions.push(rule("read", "*.env.example", "allow"));
    permissions.extend(order.opencode_permissions.iter().map(|p| rule(&p.action, &p.resource, "allow")));

    let mut servers = json!({});
    if let Some(file) = order.mcp_config {
        permissions.push(rule(&format!("{PREFIX}*"), "*", "allow"));
        let config: Value = serde_json::from_slice(&std::fs::read(file)?)?;
        let server = &config["mcpServers"][SERVER];
        let program = server["command"].as_str().context("the MCP config has no command")?;
        servers[SERVER] = json!({
            "type": "local",
            "command": [program],
            "environment": server["env"],
            // Otherwise all calls would be hidden in the tool `execute`.
            "codemode": false,
        });
    }
    Ok(json!({"update": "disable", "permissions": permissions, "mcp": {"servers": servers}}))
}

pub fn parse(transcript: &str) -> RunLog {
    let mut log = RunLog::default();
    let mut messages = Vec::new();
    let mut answer = 0;
    for event in log.events(transcript) {
        let part = &event["part"];
        match text(&event["type"]) {
            "step_start" => drop(position(&mut messages, text(&part["messageID"]))),
            // Comes once, when the call has ended.
            "tool_use" => {
                let state = &part["state"];
                let turn = position(&mut messages, text(&part["messageID"]));
                log.add_call(turn, text(&part["tool"]), PREFIX, state["input"].clone());
                if let Some(call) = log.calls.last_mut() {
                    call.is_error = state["status"] == "error";
                    let result = if call.is_error { &state["error"] } else { &state["output"] };
                    call.result = result.as_str().map(str::to_owned);
                }
            }
            // One answer can have several parts.
            "text" => {
                let turn = position(&mut messages, text(&part["messageID"]));
                if turn != answer {
                    log.final_message.clear();
                    answer = turn;
                }
                log.final_message.push_str(text(&part["text"]));
            }
            "step_finish" => {
                let tokens = &part["tokens"];
                let count = |value: &Value| value.as_f64().unwrap_or_default() as u64;
                log.input_tokens += count(&tokens["input"]);
                // Claude counts them together.
                log.output_tokens += count(&tokens["output"]) + count(&tokens["reasoning"]);
                log.cache_read_tokens += count(&tokens["cache"]["read"]);
                log.cache_write_tokens += count(&tokens["cache"]["write"]);
                if let Some(cost) = part["cost"].as_f64() {
                    *log.cost_usd.get_or_insert(0.0) += cost;
                }
                // Every other reason continues with another step.
                if part["reason"] == "stop" && log.end.is_none() {
                    log.end = Some(RunEnd::Finished);
                }
            }
            "error" => log.end = Some(RunEnd::Error),
            "reasoning" | "retry" | "background_wait" => {}
            other => log.unknown_event(other),
        }
    }
    log.turns = messages.len();
    log
}
