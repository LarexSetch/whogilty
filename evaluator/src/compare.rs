//! Compares run A with run B and decides whether B has passed. Works on the metrics that are reported.

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::config::Scoring;
use crate::run_log::SERVER;
use crate::score;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tests {
    Passed,
    Failed,
    Timeout,
    NotConfigured,
}

/// Numbers that are compared: the name of the metric and its title.
pub const NUMBERS: [(&str, &str); 7] = [
    ("input_tokens", "Input tokens"),
    ("output_tokens", "Output tokens"),
    ("cache_read_tokens", "Cache read tokens"),
    ("cache_write_tokens", "Cache write tokens"),
    ("turns", "Turns"),
    ("cost_usd", "Cost, USD"),
    ("duration_s", "Time, s"),
];

/// The comparison of two runs by their metrics. `at_start` is the result of the tests without any change.
pub fn compare(a: &Value, b: &Value, at_start: Tests) -> Value {
    let problem = [("default", a), (SERVER, b)].into_iter().find_map(|(arm, run)| trouble(arm, run));
    let mut difference = Map::new();
    if problem.is_none() {
        difference.extend(NUMBERS.map(|(name, _)| (name.to_owned(), self::difference(&a[name], &b[name]))));
    }
    json!({
        "comparable": problem.is_none(),
        "reason": problem,
        "tests_at_start": at_start,
        "tests_comparable": problem.is_none() && at_start == Tests::Passed,
        "difference": difference,
    })
}

/// Why the result of a run cannot be trusted.
fn trouble(arm: &str, run: &Value) -> Option<String> {
    if run["end"] != "finished" {
        return Some(format!("the run '{arm}' did not finish: {}", run["end"].as_str().unwrap_or("unknown")));
    }
    run["contaminated"].as_str().map(|reason| format!("the run '{arm}' is contaminated: {reason}"))
}

/// B - A. `null` if one side is unknown; no percentage of zero.
fn difference(a: &Value, b: &Value) -> Value {
    let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) else { return Value::Null };
    let percent = (a != 0.0).then(|| (b - a) / a * 100.0);
    json!({"absolute": b - a, "percent": percent})
}

/// Everything that keeps run B from passing. Tokens, turns, cost and time do not decide.
pub fn objections(a: &Value, b: &Value, comparison: &Value, score: Option<f64>, scoring: &Scoring) -> Vec<String> {
    let mut objections = Vec::new();
    match score {
        Some(score) if score::passes(score, scoring) => {}
        Some(score) => {
            objections.push(format!("the score {score:.2} is below the threshold {:.2}", scoring.threshold));
        }
        None => objections.push(format!("{SERVER} was not used")),
    }
    objections.extend(trouble(SERVER, b));
    let fails = b["tests"] == "failed" || b["tests"] == "timeout";
    if comparison["tests_comparable"] == true && a["tests"] == "passed" && fails {
        objections.push(format!("the tests passed in the run 'default', but not in the run '{SERVER}'"));
    }
    objections
}

/// Whether the score alone keeps run B from passing. A better graph fixes nothing else.
pub fn only_score_failed(objections: &[String], score: Option<f64>, scoring: &Scoring) -> bool {
    objections.len() == 1 && score.is_some_and(|score| !score::passes(score, scoring))
}

/// Whether a file probably belongs to the tests of a project.
pub fn is_test_file(path: &str) -> bool {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let is_folder = |f: &str| matches!(f, "test" | "tests" | "__tests__" | "spec" | "specs" | "testdata" | "fixtures");
    let stem = name.split('.').next().unwrap_or_default();
    folders.split('/').any(is_folder)
        || stem.split(['_', '-']).any(|word| matches!(word, "test" | "tests" | "spec"))
        || name.contains(".test.")
        || name.contains(".spec.")
        || path.ends_with("test.php")
        || path.ends_with("test.java")
}

/// Sums over all comparable evaluations of a project, for each number only over pairs that both have it.
#[derive(Debug, Default, PartialEq)]
pub struct Totals {
    pub evaluations: usize,
    /// Passed tests of A and B, where the tests can be compared.
    pub tests: (usize, usize, usize),
    /// Pairs, sum of A and sum of B, in the order of `NUMBERS`.
    pub numbers: [(usize, f64, f64); NUMBERS.len()],
}

/// `evaluations` as the backend returns them, with their runs.
pub fn totals(evaluations: &[Value]) -> Totals {
    let mut totals = Totals::default();
    for evaluation in evaluations {
        let runs = || evaluation["runs"].as_array().into_iter().flatten();
        let a = runs().find(|run| run["arm"] == "default").map(|run| &run["metrics"]);
        let b = runs().filter(|run| run["arm"] == SERVER).max_by_key(|run| run["iteration"].as_u64());
        let (Some(a), Some(b)) = (a, b.map(|run| &run["metrics"])) else { continue };
        if b["comparison"]["comparable"] != true {
            continue;
        }
        totals.evaluations += 1;
        if b["comparison"]["tests_comparable"] == true {
            totals.tests.0 += 1;
            totals.tests.1 += usize::from(a["tests"] == "passed");
            totals.tests.2 += usize::from(b["tests"] == "passed");
        }
        for ((name, _), (count, sum_a, sum_b)) in NUMBERS.iter().zip(&mut totals.numbers) {
            if let (Some(a), Some(b)) = (a[*name].as_f64(), b[*name].as_f64()) {
                *count += 1;
                *sum_a += a;
                *sum_b += b;
            }
        }
    }
    totals
}
