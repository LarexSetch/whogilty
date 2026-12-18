//! Classes, items, rules, the check of the Critic's answers and the numbers, without any agent.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};
use whogilty_runner::config::Scoring;
use whogilty_runner::critic::{accept, requests};
use whogilty_runner::files::Files;
use whogilty_runner::items::ItemKind;
use whogilty_runner::rules::{apply, utility, whogilty_calls, DecidedBy, ScoredCall};
use whogilty_runner::run_log::{Call, RunLog, Source};
use whogilty_runner::score::{of_call, of_run, passes, Flag};
use whogilty_runner::tools::{kind, Class};

use Source::{Default as Plain, Whogilty};

const ROOT: &str = "/runs/e/whogilty-0";

struct Repo {
    start: BTreeSet<String>,
    changed: BTreeSet<String>,
}

impl Repo {
    fn new() -> Self {
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        Self {
            start: set(&["src/a.rs", "src/b.rs", "src/sub/c.rs", "docs/d.md", "AGENTS.md"]),
            changed: set(&["src/a.rs", "src/new.rs"]),
        }
    }

    fn files(&self) -> Files<'_> {
        Files { worktree: Path::new(ROOT), start: &self.start, changed: &self.changed }
    }
}

fn call(source: Source, tool: &str, input: Value, result: &str) -> Call {
    let result = Some(result.to_owned());
    Call { seq: 0, turn: 0, tool: tool.to_owned(), source, input, result, is_error: false }
}

/// Every call in a turn of its own.
fn log(calls: Vec<Call>) -> RunLog {
    let numbered = calls.into_iter().enumerate().map(|(i, call)| Call { seq: i, turn: i + 1, ..call });
    RunLog { calls: numbered.collect(), ..RunLog::default() }
}

fn scored(calls: Vec<Call>) -> Vec<ScoredCall> {
    apply(&log(calls), &Repo::new().files()).0
}

fn class(source: Source, tool: &str, input: Value) -> Class {
    kind(&call(source, tool, input, "")).class
}

fn bash(command: &str) -> Call {
    call(Plain, "Bash", json!({"command": command}), "")
}

/// Kind and reference of every item of one call.
fn found(call: Call) -> Vec<(ItemKind, String)> {
    scored(vec![call]).remove(0).entries.into_iter().map(|e| (e.item.kind, e.item.reference)).collect()
}

fn references(call: Call) -> Vec<String> {
    found(call).into_iter().map(|(_, reference)| reference).collect()
}

fn context(files: &[&str], skills: &[&str]) -> Call {
    let files: Vec<Value> = files.iter().map(|id| json!({"id": id, "responsibility": "r"})).collect();
    let skills: Vec<Value> = skills.iter().map(|id| json!({"id": id, "description": "s"})).collect();
    let answer = json!({"items": [], "units": [], "files": files, "docs": [], "skills": skills});
    call(Whogilty, "contextualize", json!({"query": "q"}), &answer.to_string())
}

#[test]
fn every_tool_has_its_class() {
    for tool in ["Read", "Grep", "Glob", "WebFetch", "WebSearch", "read", "grep", "glob", "webfetch", "websearch"] {
        assert_eq!(class(Plain, tool, json!({})), Class::Retrieval, "{tool}");
    }
    let searches =
        ["contextualize", "expand_file", "search_skills", "explain_skill", "file_structure", "search_structure"];
    for tool in searches {
        assert_eq!(class(Whogilty, tool, json!({})), Class::Retrieval, "{tool}");
        assert_eq!(class(Plain, tool, json!({})), Class::Unknown, "{tool} of another server");
    }
    for (source, tool) in [(Plain, "Edit"), (Plain, "Write"), (Plain, "edit"), (Plain, "write")]
        .into_iter()
        .chain(["mutate_graph", "create_skill", "remove_skill"].map(|tool| (Whogilty, tool)))
    {
        assert_eq!(class(source, tool, json!({})), Class::Action, "{tool}");
    }
    for (source, tool) in [(Plain, "Agent"), (Plain, "mcp__other__read"), (Whogilty, "news")] {
        assert_eq!(class(source, tool, json!({})), Class::Unknown, "{tool}");
    }
}

#[test]
fn a_shell_command_is_retrieval_only_if_every_part_reads() {
    for command in [
        "cat a.txt",
        "head -5 a.txt; tail -n 3 b.txt",
        "sed -n '1,20p' a.txt",
        "sed -n -e 5p -e '/fn main/,$p' a.txt",
        "grep -rn \"fn x\" src | head -20",
        "rg 'a|b > c' src 2>/dev/null",
        "rg x 2>&1 || true",
        "find . -name '*.rs' -not -path './target/*'",
        "ls -la src && cat src/a.rs",
        "cd src && git log --oneline -5",
        "git --no-pager show HEAD:src/a.rs",
        "git -C src diff",
        "git grep x\ngit blame a.rs",
        "wc -l < a.txt",
        "grep --include=*.{rs,ts} -r 'end$' .",
        "# look first\ncat a.txt",
    ] {
        assert_eq!(kind(&bash(command)).class, Class::Retrieval, "{command}");
    }
    for command in [
        "cargo test",
        "cat a.txt > b.txt",
        "cat a.txt >> b.txt",
        "grep x a.txt | tee b.txt",
        "cat a.txt && rm a.txt",
        "cat a.txt\nrm a.txt",
        "cat a.txt & rm a.txt",
        "cat $(rm a.txt)",
        "cat \"`rm a.txt`\"",
        "grep x <(rm a.txt)",
        "cat <<EOF\nx\nEOF",
        "find . -name x -delete",
        "find . -exec rm {} +",
        "find . {-delete,-print}",
        "find . $FLAGS",
        "find . -fprint out",
        "find . -name x | xargs rm",
        "sed -i 's/a/b/' a.txt",
        "sed -n 'w out' a.txt",
        "sed -n '1p;w out' a.txt",
        "sed 's/a/b/' a.txt",
        "cat a | sort -uo a",
        "cat a | sort --output=a",
        "rg --pre ./program x",
        "git commit -m x",
        "git -c core.pager=./program log",
        "git diff --output=x",
        "git grep -O./program x",
        "git log && git push",
        "PAGER=x cat a.txt",
        "(cat a.txt)",
        "cat 'a.txt",
        "cat a &> b",
        "cat a >&b",
        "echo only",
        "",
    ] {
        assert_eq!(kind(&bash(command)).class, Class::Action, "{command}");
    }
}

#[test]
fn queries_are_short_and_have_no_source_code() {
    let query = |call: Call| kind(&call).query;
    assert_eq!(query(bash("echo 'secret source' > a.rs; cargo test")), "", "cannot be taken apart");
    assert_eq!(query(bash("python3 -c 'secret source' && cargo test")), "python3 cargo");
    assert_eq!(query(call(Plain, "Edit", json!({"file_path": "a.rs", "new_string": "secret"}), "")), "a.rs");
    assert_eq!(query(call(Plain, "Agent", json!({"prompt": "secret"}), "")), "");
    assert_eq!(query(call(Whogilty, "expand_file", json!({"ids": ["a", "b"]}), "")), "a b");
    let long = query(call(Whogilty, "contextualize", json!({"query": "ä".repeat(600)}), ""));
    assert_eq!(long.chars().count(), 500);
    let repo = Repo::new();
    let report = scored(vec![bash(&format!("cat {ROOT}/src/b.rs"))])[0].report(&repo.files());
    assert_eq!(report["query"], "cat src/b.rs");
}

#[test]
fn items_of_whogilty() {
    let unit = json!({"id": "u1", "description": "d", "files": ["src/b.rs"], "docs": ["docs/d.md"]});
    let answer = json!({
        "items": [unit], "units": [{"id": "parent", "description": "not counted"}],
        "files": [{"id": "src/b.rs"}], "docs": [{"id": "docs/d.md"}], "skills": [{"id": "some-skill"}],
    });
    let expected = [
        (ItemKind::Unit, "u1"),
        (ItemKind::File, "src/b.rs"),
        (ItemKind::Doc, "docs/d.md"),
        (ItemKind::Skill, "some-skill"),
    ];
    let items = found(call(Whogilty, "contextualize", json!({}), &answer.to_string()));
    assert_eq!(items, expected.map(|(kind, name)| (kind, name.to_owned())));

    let answer = json!({"items": [{"source": "src/a.rs", "target": "src/b.rs"}],
                        "files": [{"id": "src/a.rs"}, {"id": "src/b.rs"}], "skills": [{"id": "x"}]});
    let items = references(call(Whogilty, "expand_file", json!({}), &answer.to_string()));
    assert_eq!(items, ["src/a.rs", "src/b.rs"]);
    let answer = json!({"items": [{"id": "skill-1"}, {"id": "skill-2"}]});
    assert_eq!(references(call(Whogilty, "search_skills", json!({}), &answer.to_string())), ["skill-1", "skill-2"]);
    let answer = json!({"id": "skill-1", "description": "d", "explanation": "e"});
    assert_eq!(found(call(Whogilty, "explain_skill", json!({}), &answer.to_string())).len(), 1);

    let mut method = json!({"id": "2", "name": "run", "lines": [4, 5]});
    let sources = |method: &Value| {
        let nodes = json!([{"id": "1", "name": "Runner", "lines": [1, 9], "childs": [method]}, {"id": "3", "lines": [12, 13]}]);
        json!({"sources": [{"id": "src/b.rs", "type": "file", "nodes": nodes}]}).to_string()
    };
    let structure = |answer: &str| references(call(Whogilty, "file_structure", json!({}), answer));
    assert_eq!(structure(&sources(&method)), ["src/b.rs#Runner", "src/b.rs#Runner.run", "src/b.rs#L12"]);
    method["match"] = json!(true);
    assert_eq!(structure(&sources(&method)), ["src/b.rs#Runner.run"], "only matches");
    let answer = json!({"items": [{"id": "2", "sourceId": "src/b.rs", "name": "Runner.run", "lines": [4, 5]}]});
    let items = references(call(Whogilty, "search_structure", json!({}), &answer.to_string()));
    assert_eq!(items, ["src/b.rs#Runner.run"]);
}

#[test]
fn items_of_default_tools() {
    let absolute = format!("{ROOT}/src/b.rs");
    assert_eq!(references(call(Plain, "Read", json!({"file_path": absolute}), "text")), ["src/b.rs"]);
    assert_eq!(references(call(Plain, "read", json!({"filePath": "./src/../src/b.rs"}), "text")), ["src/b.rs"]);
    let grep = |input: Value, result: &str| references(call(Plain, "Grep", input, result));
    let result = format!("{ROOT}/src/b.rs:3:x\n{ROOT}/src/b.rs:9:x\nsrc/sub/c.rs:1:x");
    assert_eq!(grep(json!({"pattern": "x"}), &result), ["src/b.rs", "src/sub/c.rs"]);
    assert_eq!(grep(json!({"pattern": "x", "path": "src/b.rs"}), "3:x"), ["src/b.rs"], "one file is not named");
    assert!(grep(json!({"pattern": "x"}), "No matches found").is_empty());
    assert_eq!(found(call(Plain, "Grep", json!({}), "strange")), [(ItemKind::Text, "Grep".to_owned())]);
    assert_eq!(references(call(Plain, "Glob", json!({"pattern": "*"}), "src/a.rs\nsrc/b.rs")), ["src/a.rs", "src/b.rs"]);

    let page = call(Plain, "WebFetch", json!({"url": "https://example.com/a"}), "text");
    assert_eq!(found(page), [(ItemKind::Url, "https://example.com/a".to_owned())]);
    let links = r#"Links: [{"title":"A","url":"https://example.com/a"},{"url":"https://example.com/b"}] See https://example.com/a."#;
    let items = references(call(Plain, "WebSearch", json!({"query": "q"}), links));
    assert_eq!(items, ["https://example.com/a", "https://example.com/b"]);
    assert!(references(call(Plain, "Edit", json!({"file_path": "src/b.rs"}), "ok")).is_empty());
}

#[test]
fn items_of_shell_commands() {
    let shell = |command: &str, result: &str| references(Call { result: Some(result.to_owned()), ..bash(command) });
    assert_eq!(shell("cat src/b.rs && head docs/d.md", "x"), ["src/b.rs", "docs/d.md"]);
    assert_eq!(shell("cd src && cat sub/c.rs", "x"), ["src/sub/c.rs"]);
    assert_eq!(shell("cd src && grep -rn x .", "./b.rs:1:x\n./sub/c.rs:2:x"), ["src/b.rs", "src/sub/c.rs"]);
    assert_eq!(shell("grep -n x src/b.rs", "1:x"), ["src/b.rs"]);
    assert_eq!(shell("grep x src/a.rs src/b.rs", "src/b.rs:x"), ["src/b.rs"], "only files with a match");
    assert_eq!(shell("ls -l src", "total 8\n-rw-r--r-- 1 u u 5 Dec 1 10:00 b.rs"), ["src/b.rs"]);
    assert_eq!(shell("git diff HEAD~1", "diff --git a/src/b.rs b/src/b.rs\n--- a/src/b.rs\n+++ b/src/b.rs"), ["src/b.rs"]);
    assert_eq!(shell("git log --oneline", "abc1234 work"), ["Bash"], "the whole output");
    assert!(shell("grep x src/b.rs", "").is_empty());
}

#[test]
fn rules_come_before_the_critic() {
    let decisions = |calls: Vec<Call>| {
        let calls = scored(calls);
        let entries = calls[0].entries.iter().map(|e| e.decision.as_ref().map(|d| (d.flag, d.stale)));
        entries.collect::<Vec<_>>()
    };
    let search = || context(&["src/a.rs", "src/b.rs", "src/gone.rs"], &[]);
    let used = Some((Flag::Used, false));
    assert_eq!(decisions(vec![search()]), [used, None, Some((Flag::Irrelevant, true))]);
    for open in [
        call(Plain, "Read", json!({"file_path": format!("{ROOT}/src/gone.rs")}), "File does not exist"),
        bash("cd src && cat gone.rs"),
        bash("cat src/gone.rs | while read x; do echo $x; done"),
        call(Whogilty, "file_structure", json!({"paths": ["src/gone.rs"]}), "{}"),
    ] {
        let input = open.input.clone();
        assert_eq!(decisions(vec![search(), open]), [used, None, Some((Flag::Confusing, true))], "{input}");
    }
    // The run created and deleted it.
    let write = call(Plain, "Write", json!({"file_path": "src/gone.rs"}), "ok");
    assert_eq!(apply(&log(vec![write, search()]), &Repo::new().files()).0[1].entries[2].decision, None);
    // A parallel call did not know the answer.
    let mut parallel = log(vec![search(), bash("cat src/gone.rs")]);
    parallel.calls[1].turn = 1;
    let calls = apply(&parallel, &Repo::new().files()).0;
    assert_eq!(calls[0].entries[2].decision.as_ref().unwrap().flag, Flag::Irrelevant);
    // Reading a file of the diff helped in run A too; a missing file there says nothing about a graph.
    assert_eq!(decisions(vec![call(Plain, "Read", json!({"file_path": "src/a.rs"}), "x")]), [used]);
    assert_eq!(decisions(vec![call(Plain, "Read", json!({"file_path": "/tmp/x"}), "x")]), [None]);
}

fn answer(item: &str, flag: &str, evidence: Value) -> Value {
    json!({"item": item, "flag": flag, "reason": "Because\nof this.", "evidence": evidence})
}

#[test]
fn the_critic_decides_the_rest() {
    let repo = Repo::new();
    let explain = call(Whogilty, "explain_skill", json!({"id": "opened-skill"}), r#"{"id":"opened-skill"}"#);
    let mut log = log(vec![context(&["src/a.rs", "src/b.rs", "docs/d.md"], &["opened-skill", "other-skill"]), explain]);
    log.final_message = "See d.md.".to_owned();
    let (mut calls, _) = apply(&log, &repo.files());
    let diff = format!("diff --git a/big b/big\n{}\ndiff --git a/src/a.rs b/src/a.rs\n+last", "x".repeat(50_000));
    let requests = requests("The task", &diff, &log, &calls, &repo.files());
    assert_eq!(requests.len(), 1);
    let prompt = &requests[0].prompt;
    assert!(prompt.contains("The task") && prompt.contains("+last") && prompt.len() < 30_000, "{}", prompt.len());
    let lines: Vec<Value> = prompt.split("=== ITEMS ===").nth(1).unwrap().trim().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    let noticed: Vec<_> = lines.iter().map(|l| (l["item"].as_str().unwrap(), l["noticed"] == true)).collect();
    assert_eq!(noticed, [("c0.1", false), ("c0.2", true), ("c0.3", true), ("c0.4", false), ("c1.0", false)]);

    let good = || {
        vec![
            answer("c0.1", "relevant", json!([{"call": 1}, {"path": "./src/b.rs"}])),
            answer("c0.2", "used", json!([])),
            answer("c0.3", "confusing", json!([])),
            answer("c0.4", "irrelevant", json!([])),
            answer("c1.0", "irrelevant", json!([])),
        ]
    };
    let with = |index: usize, value: Value| {
        let mut answers = good();
        answers[index] = value;
        json!(answers).to_string()
    };
    for (text, problem) in [
        ("I think so.".to_owned(), "not JSON"),
        (json!({"items": good()}).to_string(), "not JSON"),
        (json!(good()[1..]).to_string(), "1 of 5 items are missing"),
        (with(1, answer("c0.1", "used", json!([{"call": 0}]))), "c0.1 appears twice"),
        (with(1, answer("c9.9", "used", json!([]))), "unknown item 'c9.9'"),
        (with(1, answer("c0.0", "used", json!([]))), "unknown item 'c0.0'"),
        (with(1, answer("c0.2", "great", json!([]))), "unknown flag"),
        (with(1, answer("c0.2", "used", json!([{"call": 7}]))), "does not exist"),
        (with(1, answer("c0.2", "used", json!([{"path": "src/invented.rs"}]))), "does not exist"),
        (with(1, answer("c0.2", "used", json!([{"line": 1}]))), "not JSON"),
        (with(0, answer("c0.1", "relevant", json!([]))), "never opened or mentioned"),
        (with(1, json!({"item": "c0.2", "flag": "used", "reason": " "})), "no reason"),
    ] {
        let error = accept(&text, &requests[0], &mut calls, &repo.files()).unwrap_err();
        assert!(error.contains(problem), "{error} instead of {problem}");
        assert!(calls[0].entries[1].decision.is_none(), "nothing changes with a wrong answer");
    }

    let fenced = format!("```json\n{}\n```", json!(good()));
    accept(&fenced, &requests[0], &mut calls, &repo.files()).unwrap();
    let report = calls[0].report(&repo.files());
    let flags: Vec<_> = report["items"].as_array().unwrap().iter().map(|i| (&i["flag"], &i["decided_by"])).collect();
    let expected = json!([["used", "rule"], ["relevant", "critic"], ["used", "critic"], ["relevant", "rule"], ["irrelevant", "critic"]]);
    assert_eq!(json!(flags), expected, "an opened skill is at least relevant");
    let item = &report["items"][1];
    assert_eq!(item["evidence"], json!([{"call": 1}, {"path": "src/b.rs"}]));
    assert_eq!((&item["reason"], &item["rank"]), (&json!("Because of this."), &json!(1)));
    assert_eq!((&report["item_count"], &report["utility"]), (&json!(5), &json!(0.5)));
    assert_eq!(calls[0].entries[4].decision.as_ref().unwrap().decided_by, DecidedBy::Critic);
}

#[test]
fn many_items_go_into_several_requests() {
    let names: Vec<String> = (0..130).map(|i| format!("skill-number-{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (repo, log) = (Repo::new(), log(vec![context(&[], &names)]));
    let (calls, _) = apply(&log, &repo.files());
    assert_eq!(requests("t", "", &log, &calls, &repo.files()).len(), 3);
    assert!(requests("t", "", &log, &[], &repo.files()).is_empty(), "nothing to decide, nothing to pay");
}

#[test]
fn calls_without_items_count_only_in_k() {
    let failed = Call { is_error: true, ..context(&["src/a.rs"], &[]) };
    let cut_off = Call { result: None, ..context(&["src/a.rs"], &[]) };
    let shortened = call(Whogilty, "contextualize", json!({}), "{\"items\": [");
    let mutate = call(Whogilty, "mutate_graph", json!({}), "{}");
    let read = call(Plain, "Read", json!({"file_path": "src/a.rs"}), "x");
    let log = log(vec![context(&["src/a.rs"], &[]), context(&[], &[]), failed, cut_off, shortened, mutate, read]);
    let (calls, unreadable) = apply(&log, &Repo::new().files());
    assert_eq!((whogilty_calls(&calls), utility(&calls, Whogilty), unreadable), (5, Some(1.0), vec![4]));
    assert_eq!(utility(&calls, Plain), Some(1.0));
    let report = calls[2].report(&Repo::new().files());
    assert_eq!((&report["utility"], &report["item_count"]), (&Value::Null, &json!(0)));

    for calls in [vec![], vec![call(Whogilty, "mutate_graph", json!({}), "{}")], vec![context(&[], &[])]] {
        assert_eq!(utility(&scored(calls), Whogilty), None, "no score");
    }
}

#[test]
fn the_numbers_of_the_specification() {
    let flags = [Flag::Used, Flag::Relevant, Flag::Confusing, Flag::Irrelevant];
    assert_eq!(of_call(&flags), Some(0.0));
    assert_eq!(of_call(&[]), None);
    let scoring = Scoring::default();
    assert_eq!(of_run(1.0, 3, &scoring), 1.0, "free calls");
    assert!((of_run(1.0, 13, &scoring) - 0.5).abs() < 1e-9);
    assert!(passes(of_run(1.0, 13, &scoring), &scoring));
    assert!(!passes(of_run(1.0, 14, &scoring), &scoring));
    assert!(passes(0.5 - 1e-10, &scoring) && !passes(0.4999, &scoring));
}
