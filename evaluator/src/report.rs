//! The report of an evaluation as Markdown, for the local folder.

use std::fmt::Write;

use serde_json::Value;

use crate::compare::{Totals, NUMBERS};
use crate::optimizer::{Earlier, Proposal};
use crate::replay::Replay;

/// The changes of the graph that the last run B had.
pub struct Change<'a> {
    pub proposal: &'a Proposal,
    pub replay: &'a Replay,
}

pub struct Report<'a> {
    pub title: &'a str,
    /// Passed, or why not.
    pub result: &'a str,
    /// Reports of the runs as they were sent.
    pub a: &'a Value,
    pub b: &'a Value,
    /// Iterations before the last one that had changes of the graph too.
    pub earlier: &'a [Earlier],
    pub change: Option<Change<'a>>,
    /// `None` if the other evaluations could not be read.
    pub totals: Option<&'a Totals>,
}

impl Report<'_> {
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        // Writing into a string cannot fail.
        let _ = self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) -> std::fmt::Result {
        let (a, b) = (&self.a["metrics"], &self.b["metrics"]);
        let comparison = &b["comparison"];
        writeln!(out, "# Evaluation: {}\n", line(self.title))?;
        writeln!(out, "Result: {}  ", line(self.result))?;
        writeln!(out, "Score: {}\n", number(&self.b["score"]))?;
        self.write_changes(out)?;

        writeln!(out, "## Comparison\n")?;
        if let Some(reason) = comparison["reason"].as_str() {
            writeln!(out, "Not comparable: {}\n", line(reason))?;
        }
        writeln!(out, "One run each, so chance has a large part in the differences.\n")?;
        writeln!(out, "| | A: default | B: whogilty | B - A | % |\n|---|---|---|---|---|")?;
        for (name, title) in [("end", "End"), ("tests", "Tests")] {
            writeln!(out, "| {title} | {} | {} | | |", text(&a[name]), text(&b[name]))?;
        }
        let rows = NUMBERS.iter().chain(&[("files_changed", "Files changed"), ("lines_changed", "Lines changed")]);
        for (name, title) in rows {
            let difference = &comparison["difference"][*name];
            let (absolute, percent) = (number(&difference["absolute"]), number(&difference["percent"]));
            writeln!(out, "| {title} | {} | {} | {absolute} | {percent} |", number(&a[*name]), number(&b[*name]))?;
        }
        writeln!(out)?;
        if comparison["tests_comparable"] != true {
            let at_start = text(&comparison["tests_at_start"]);
            writeln!(out, "The tests are not comparable. Result on the start commit: {at_start}.\n")?;
        }
        for (arm, metrics) in [("A", a), ("B", b)] {
            let changed: Vec<&str> = list(&metrics["changed_tests"]).filter_map(Value::as_str).collect();
            if !changed.is_empty() {
                writeln!(out, "Run {arm} changed tests, so their result proves less: {}\n", line(&changed.join(", ")))?;
            }
        }

        writeln!(out, "## All Evaluations of the Project\n")?;
        match self.totals {
            None => writeln!(out, "Could not be read.\n")?,
            Some(totals) => write_totals(out, totals)?,
        }
        for (title, run) in [("A: default", self.a), ("B: whogilty", self.b)] {
            writeln!(out, "## Calls of {title}\n")?;
            for call in list(&run["calls"]) {
                write_call(out, call)?;
            }
            writeln!(out)?;
        }
        Ok(())
    }

    fn write_changes(&self, out: &mut String) -> std::fmt::Result {
        for Earlier { iteration, result, proposal, .. } in self.earlier {
            writeln!(out, "## Changes of the Graph in Iteration {iteration}\n\nNot enough: {}\n", line(result))?;
            write_ops(out, proposal)?;
        }
        if let Some(Change { proposal, replay }) = &self.change {
            writeln!(out, "## Changes of the Graph in Iteration {}\n", number(&self.b["iteration"]))?;
            write_ops(out, proposal)?;
            writeln!(out, "Searches of other tasks:\n\n```\n{}```\n", replay.text())?;
        }
        Ok(())
    }
}

/// Every op with its reason.
fn write_ops(out: &mut String, proposal: &Proposal) -> std::fmt::Result {
    for op in &proposal.ops {
        let why = op["opid"].as_str().and_then(|opid| proposal.why.get(opid)).map_or("-", String::as_str);
        writeln!(out, "- {}\n  - {op}", line(why))?;
    }
    writeln!(out)
}

fn write_totals(out: &mut String, totals: &Totals) -> std::fmt::Result {
    let (count, a, b) = totals.tests;
    writeln!(out, "Comparable evaluations: {}. Tests passed: A {a}, B {b} of {count}.\n", totals.evaluations)?;
    writeln!(out, "| Sum | Evaluations | A | B |\n|---|---|---|---|")?;
    for ((_, title), (count, a, b)) in NUMBERS.iter().zip(&totals.numbers) {
        writeln!(out, "| {title} | {count} | {} | {} |", rounded(*a), rounded(*b))?;
    }
    writeln!(out)
}

fn write_call(out: &mut String, call: &Value) -> std::fmt::Result {
    let (seq, tool, class) = (number(&call["seq"]), text(&call["tool"]), text(&call["class"]));
    writeln!(out, "- {seq} **{tool}** ({class}, utility {}): {}", number(&call["utility"]), text(&call["query"]))?;
    for item in list(&call["items"]) {
        let stale = if item["stale"] == true { ", stale" } else { "" };
        let (flag, by, name) = (text(&item["flag"]), text(&item["decided_by"]), text(&item["ref"]));
        writeln!(out, "  - {flag}{stale} ({by}) {name}: {} {}", text(&item["reason"]), item["evidence"])?;
    }
    Ok(())
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text(value: &Value) -> String {
    value.as_str().map_or_else(|| "-".to_owned(), line)
}

/// One line that cannot break a table.
fn line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|")
}

fn number(value: &Value) -> String {
    value.as_f64().map_or_else(|| "-".to_owned(), rounded)
}

fn rounded(number: f64) -> String {
    if number.fract() == 0.0 { format!("{number}") } else { format!("{number:.2}") }
}
