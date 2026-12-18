//! The comparison of both runs, the pass conditions, the report, and the search for later work.

mod common;

use std::path::Path;

use common::{commit, git, World};
use serde_json::{json, Value};
use whogilty_runner::compare::{compare, is_test_file, objections, totals, Tests};
use whogilty_runner::config::Scoring;
use whogilty_runner::git::Repository;
use whogilty_runner::history::{suspects, Suspect};
use whogilty_runner::report::Report;
use whogilty_runner::run_log::{Call, RunLog, Source};

fn metrics(tests: &str) -> Value {
    json!({"end": "finished", "contaminated": null, "tests": tests, "input_tokens": 100, "turns": 4, "cost_usd": 0.5})
}

/// The objections to B with a perfect score.
fn objections_to(a: &Value, b: &Value, at_start: Tests) -> Vec<String> {
    objections(a, b, &compare(a, b, at_start), Some(1.0), &Scoring::default())
}

#[test]
fn tests_decide_only_if_a_passed_and_b_did_not() {
    let results = ["passed", "failed", "timeout", "not_configured"];
    for a in results {
        for b in results {
            let refused = a == "passed" && matches!(b, "failed" | "timeout");
            let found = objections_to(&metrics(a), &metrics(b), Tests::Passed);
            assert_eq!(found.len(), usize::from(refused), "A {a}, B {b}: {found:?}");
            // Tests that do not pass without any change say nothing.
            for at_start in [Tests::Failed, Tests::Timeout, Tests::NotConfigured] {
                assert_eq!(compare(&metrics(a), &metrics(b), at_start)["tests_comparable"], false);
                assert!(objections_to(&metrics(a), &metrics(b), at_start).is_empty(), "A {a}, B {b}");
            }
        }
    }
}

#[test]
fn unfinished_and_contaminated_runs() {
    let good = metrics("passed");
    for (name, value) in [("end", "timeout"), ("contaminated", "call 3 looked at all branches")] {
        let mut bad = metrics("failed");
        bad[name] = json!(value);
        let found = objections_to(&good, &bad, Tests::Passed);
        assert!(found.len() == 1 && found[0].contains("'whogilty'") && found[0].contains(value), "{found:?}");
        // B keeps its score if only A cannot be trusted.
        assert!(objections_to(&bad, &good, Tests::Passed).is_empty());
        let comparison = compare(&bad, &good, Tests::Passed);
        assert_eq!((&comparison["comparable"], &comparison["difference"]), (&json!(false), &json!({})));
        assert!(comparison["reason"].as_str().unwrap().contains("'default'"));
    }
    let comparison = compare(&good, &good, Tests::Passed);
    let scoring = Scoring::default();
    assert_eq!(objections(&good, &good, &comparison, None, &scoring), ["whogilty was not used"]);
    assert_eq!(objections(&good, &good, &comparison, Some(0.4), &scoring).len(), 1);
}

#[test]
fn differences_with_missing_values_and_zero() {
    let (mut a, mut b) = (metrics("passed"), metrics("passed"));
    a["cost_usd"] = Value::Null;
    a["turns"] = json!(0);
    b["input_tokens"] = json!(75);
    let difference = compare(&a, &b, Tests::Passed)["difference"].clone();
    assert_eq!(difference["input_tokens"], json!({"absolute": -25.0, "percent": -25.0}));
    assert_eq!(difference["turns"], json!({"absolute": 4.0, "percent": null}));
    assert_eq!(difference["cost_usd"], Value::Null);
}

#[test]
fn totals_count_only_comparable_pairs() {
    let evaluation = |a: Value, mut b: Value| {
        b["comparison"] = compare(&a, &b, Tests::Passed);
        json!({"runs": [{"arm": "default", "iteration": 0, "metrics": a},
                        {"arm": "whogilty", "iteration": 0, "metrics": b}]})
    };
    let mut no_cost = metrics("failed");
    no_cost["cost_usd"] = Value::Null;
    let mut unfinished = metrics("passed");
    unfinished["end"] = json!("budget");
    let evaluations = [
        evaluation(metrics("passed"), metrics("passed")),
        evaluation(metrics("passed"), no_cost),
        evaluation(unfinished, metrics("passed")),
        json!({"runs": []}),
    ];
    let totals = totals(&evaluations);
    assert_eq!((totals.evaluations, totals.tests), (2, (2, 2, 1)));
    assert_eq!((totals.numbers[0], totals.numbers[5]), ((2, 200.0, 200.0), (1, 0.5, 0.5)));
}

#[test]
fn test_files_are_recognized() {
    for path in ["tests/a.rs", "src/__tests__/a.ts", "a.test.ts", "src/b.spec.js", "test_a.py", "a_test.go", "src/UserTest.php"] {
        assert!(is_test_file(path), "{path}");
    }
    for path in ["src/a.rs", "src/contest.rs", "latest/a.rs", "docs/specs.md.txt/x"] {
        assert!(!is_test_file(path), "{path}");
    }
}

#[test]
fn the_report_shows_both_runs() {
    let a = json!({"metrics": metrics("passed"), "score": null, "calls": []});
    let mut b = json!({"metrics": metrics("failed"), "score": 0.25, "calls": [{
        "seq": 3, "tool": "contextualize", "class": "retrieval", "query": "two\nlines", "utility": 1.0,
        "items": [{"ref": "gone.rs", "flag": "confusing", "stale": true, "decided_by": "rule", "reason": "r", "evidence": [{"call": 4}]}],
    }]});
    b["metrics"]["changed_tests"] = json!(["tests/a.rs"]);
    b["metrics"]["comparison"] = compare(&a["metrics"], &b["metrics"], Tests::Passed);
    let objections = ["no | good".to_owned()];
    let result = objections.join("; ");
    let report = Report { title: "Title", result: &result, a: &a, b: &b, earlier: &[], change: None, totals: None };
    let text = report.markdown();
    for part in [
        "# Evaluation: Title",
        "Result: no \\| good",
        "Score: 0.25",
        "One run each",
        "| Tests | passed | failed | | |",
        "| Input tokens | 100 | 100 | 0 | 0 |",
        "| Time, s | - | - | - | - |",
        "Run B changed tests, so their result proves less: tests/a.rs",
        "Could not be read",
        "- 3 **contextualize** (retrieval, utility 1): two lines",
        "  - confusing, stale (rule) gone.rs: r [{\"call\":4}]",
    ] {
        assert!(text.contains(part), "'{part}' is missing in\n{text}");
    }
}

/// What is suspicious in one shell command.
fn of(command: &str) -> Vec<Suspect> {
    let call = Call {
        seq: 0,
        turn: 1,
        tool: "Bash".to_owned(),
        source: Source::Default,
        input: json!({"command": command}),
        result: None,
        is_error: false,
    };
    let log = RunLog { calls: vec![call], ..RunLog::default() };
    suspects(&log, Path::new("/home/me/project")).into_iter().map(|(_, suspect)| suspect).collect()
}

#[test]
fn git_commands_are_searched_for_commits() {
    let revision = |name: &str| Suspect::Revision(name.to_owned());
    assert_eq!(of("git log"), []);
    assert_eq!(of("git log --oneline -5 -- main"), [], "a path");
    assert_eq!(of("git add --all && git commit -m main"), [], "shows nothing");
    assert_eq!(of("git log --all | head"), [Suspect::Option("git log --all".to_owned())]);
    assert_eq!(of("git rev-list --branches=x"), [Suspect::Option("git rev-list --branches".to_owned()), revision("x")]);
    assert_eq!(of("git diff main...work"), [revision("main"), revision("work")]);
    assert_eq!(of("git show 'main:src/a.rs'"), [revision("main")]);
    assert_eq!(of("git --no-pager -c a=b log ^old new"), [revision("old"), revision("new")]);
    assert_eq!(of("x=$(git show abc123) && echo \"$x\""), [revision("abc123")], "not taken apart exactly");
    assert_eq!(of("git stash pop"), [revision("refs/stash"), revision("pop")]);
    assert_eq!(of("git restore --source=main a.rs"), [revision("main"), revision("a.rs")]);
    assert_eq!(of("cat /home/me/project/src/a.rs"), [Suspect::RealRepository]);
    assert_eq!(of("cat /home/me/project-runs/a.rs"), [], "another folder");
}

#[tokio::test]
async fn git_knows_what_belongs_to_the_start_commit() {
    let world = World::new().await;
    let solution = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["branch", "code.txt"]);
    git(&world.repo, &["tag", "old", &world.commit]);
    let path = world.path("tree");
    let repository = Repository::new(&world.repo);
    let worktree = repository.add_worktree(&path, &world.commit).await.unwrap();
    let since = 1_790_000_000;
    for (revision, foreign) in [
        ("HEAD", false),
        ("old", false),
        (world.commit.as_str(), false),
        (&world.commit[..8], false),
        ("main", true),
        (&solution, true),
        (&solution[..8], true),
        ("main~1", false),
        ("missing", false),
        ("src/a.rs", false),
    ] {
        assert_eq!(worktree.is_foreign(revision, since).await.unwrap(), foreign, "{revision}");
    }
    // A commit of the run itself, which is newer than its start.
    std::fs::write(path.join("code.txt"), "own\nwork\n").unwrap();
    std::fs::write(path.join("data.bin"), [0, 1, 2]).unwrap();
    commit(&path, "own");
    assert!(worktree.is_foreign("HEAD", since).await.unwrap(), "made before");
    assert!(!worktree.is_foreign("HEAD", 0).await.unwrap());
    let changes = worktree.changes().await.unwrap();
    assert_eq!(changes.files.iter().collect::<Vec<_>>(), ["code.txt", "data.bin"]);
    assert_eq!(changes.lines, 3, "two added, one removed");
    repository.remove_worktree(&path).await.unwrap();
}
