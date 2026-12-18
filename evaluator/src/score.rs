//! The numbers: modifiers of the flags, utility of a call and of a run.

use serde::Serialize;

use crate::config::Scoring;

const TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Flag {
    Used,
    Relevant,
    Irrelevant,
    Confusing,
}

impl Flag {
    pub fn parse(label: &str) -> Option<Self> {
        Some(match label {
            "used" => Flag::Used,
            "relevant" => Flag::Relevant,
            "irrelevant" => Flag::Irrelevant,
            "confusing" => Flag::Confusing,
            _ => return None,
        })
    }

    pub fn modifier(self) -> f64 {
        match self {
            Flag::Used => 1.0,
            Flag::Relevant => 0.5,
            Flag::Irrelevant => -0.5,
            Flag::Confusing => -1.0,
        }
    }
}

/// `U_call`; `None` without items.
pub fn of_call(flags: &[Flag]) -> Option<f64> {
    mean(flags.iter().map(|flag| flag.modifier()))
}

/// `U_raw`: the mean of the calls that have a utility.
pub fn mean(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let (count, sum) = values.into_iter().fold((0u32, 0.0), |(count, sum), value| (count + 1, sum + value));
    (count > 0).then(|| sum / f64::from(count))
}

/// `U_run`. `calls` are all whogilty retrieval calls, also empty and failed ones.
pub fn of_run(raw: f64, calls: usize, scoring: &Scoring) -> f64 {
    let penalized = calls.saturating_sub(scoring.free_calls as usize);
    raw - scoring.turn_penalty * penalized as f64
}

pub fn passes(score: f64, scoring: &Scoring) -> bool {
    score >= scoring.threshold - TOLERANCE
}
