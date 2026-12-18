//! Claude Code: its command line and its `stream-json` output. Checked with version 2.1.352.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde_json::{json, Value};
use tokio::process::Command;

use crate::agent::{in_worktree, Order, Role};
use crate::run_log::{position, text, RunEnd, RunLog, SERVER};

const PREFIX: &str = "mcp__whogilty__";

/// Tools that reach out of the run: branches of the real repository, other sessions, schedules, the user.
const REMOVED_TOOLS: [&str; 9] = [
    "EnterWorktree",
    "ListAgents",
    "SendMessage",
    "RemoteTrigger",
    "CronCreate",
    "CronDelete",
    "ScheduleWakeup",
    "PushNotification",
    "SavePlugin",
];

/// Set if the runner itself was started by Claude. Variables with credentials are not in the list.
const SESSION_VARIABLES: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

pub fn command(program: &Path, order: &Order<'_>) -> Result<Command> {
    let mut command = in_worktree(program, order.worktree, order.env);
    for name in SESSION_VARIABLES.into_iter().filter(|name| !order.env.contains_key(*name)) {
        command.env_remove(name);
    }
    // All worktrees of a repository share one memory, which would bring earlier work into the run.
    command.env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    // Both runs need the same version.
    command.env("DISABLE_AUTOUPDATER", "1");

    command.args(["-p", "--output-format", "stream-json", "--verbose", "--no-session-persistence"]);
    command.args(["--setting-sources", "project", "--strict-mcp-config", "--mcp-config"]);
    match order.mcp_config {
        Some(config) => command.arg(config),
        None => {
            let empty = order.config_dir.join("mcp.json");
            std::fs::write(&empty, json!({"mcpServers": {}}).to_string())?;
            command.arg(empty)
        }
    };
    command.args(["--permission-prompts", "none"]);
    match order.role {
        Role::Worker => {
            command.args(["--permission-mode", "acceptEdits", "--disallowedTools"]).args(REMOVED_TOOLS);
        }
        Role::Critic => drop(command.args(["--tools", ""])),
        // Files outside of the worktree would need a permission, which nobody gives.
        Role::Optimizer => drop(command.args(["--tools", "Read,Grep,Glob"])),
    }
    let server = order.mcp_config.map(|_| format!("mcp__{SERVER}"));
    let allowed: Vec<&String> = order.allowed_tools.iter().chain(&server).collect();
    if !allowed.is_empty() {
        command.arg("--allowedTools").args(allowed);
    }
    if let Some(model) = order.model {
        command.args(["--model", model]);
    }
    command.args(["--max-budget-usd", &order.max_budget_usd.to_string()]);
    Ok(command)
}

pub fn parse(transcript: &str) -> RunLog {
    let mut log = RunLog::default();
    let mut messages = Vec::new();
    let mut usages: HashMap<usize, Value> = HashMap::new();
    let mut calls: HashMap<String, usize> = HashMap::new();
    for event in log.events(transcript) {
        match text(&event["type"]) {
            "system" if event["subtype"] == "init" => {
                log.model = event["model"].as_str().map(str::to_owned);
                let servers = event["mcp_servers"].as_array().into_iter().flatten();
                log.server_failed = servers.into_iter().any(|s| s["name"] == SERVER && s["status"] == "failed");
            }
            // One answer of the model can come in several events with the same id.
            "assistant" => {
                let message = &event["message"];
                let turn = position(&mut messages, text(&message["id"]));
                usages.insert(turn, message["usage"].clone());
                for block in message["content"].as_array().into_iter().flatten() {
                    match text(&block["type"]) {
                        "tool_use" => {
                            calls.insert(text(&block["id"]).to_owned(), log.calls.len());
                            log.add_call(turn, text(&block["name"]), PREFIX, block["input"].clone());
                        }
                        "text" if event["parent_tool_use_id"].is_null() => {
                            log.final_message = text(&block["text"]).to_owned();
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    let call = calls.get(text(&block["tool_use_id"]));
                    if let Some(call) = call.filter(|_| block["type"] == "tool_result") {
                        log.calls[*call].result = Some(result_text(&block["content"]));
                        log.calls[*call].is_error = block["is_error"] == true;
                    }
                }
            }
            "result" => {
                log.end = Some(match text(&event["subtype"]) {
                    "error_max_budget_usd" => RunEnd::Budget,
                    "success" if event["is_error"] != true => RunEnd::Finished,
                    _ => RunEnd::Error,
                });
                log.cost_usd = event["total_cost_usd"].as_f64();
                if let Some(message) = event["result"].as_str() {
                    log.final_message = message.to_owned();
                }
                // `usage` of this event has no subagents, `modelUsage` has.
                let models = event["modelUsage"].as_object();
                let models: Vec<&Value> = models.into_iter().flat_map(|m| m.values()).collect();
                if !models.is_empty() {
                    let sum = |name: &str| models.iter().filter_map(|m| m[name].as_u64()).sum();
                    log.input_tokens = sum("inputTokens");
                    log.output_tokens = sum("outputTokens");
                    log.cache_read_tokens = sum("cacheReadInputTokens");
                    log.cache_write_tokens = sum("cacheCreationInputTokens");
                }
            }
            "system" | "rate_limit_event" => {}
            other => log.unknown_event(other),
        }
    }
    log.turns = messages.len();
    if log.end.is_none() {
        let sum = |name: &str| usages.values().filter_map(|u| u[name].as_u64()).sum();
        log.input_tokens = sum("input_tokens");
        log.output_tokens = sum("output_tokens");
        log.cache_read_tokens = sum("cache_read_input_tokens");
        log.cache_write_tokens = sum("cache_creation_input_tokens");
    }
    log
}

/// The content of a result is a text or a list of blocks.
fn result_text(content: &Value) -> String {
    let Some(blocks) = content.as_array() else { return text(content).to_owned() };
    let parts = blocks.iter().map(|block| match block["text"].as_str() {
        Some(text) => text.to_owned(),
        None => format!("[{}]", text(&block["type"])),
    });
    parts.collect::<Vec<_>>().join("\n")
}
