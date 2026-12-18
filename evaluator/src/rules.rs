//! What can be said about an item without the Critic, from facts of the run.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::files::Files;
use crate::items::{arguments, items, Item, ItemKind};
use crate::run_log::{Call, RunLog, Source};
use crate::score::{self, Flag};
use crate::shell;
use crate::tools::{self, command, is_shell, strings, Class, Content, Kind, PATH_INPUTS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DecidedBy {
    Rule,
    Critic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Evidence {
    Call(usize),
    Path(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub flag: Flag,
    pub stale: bool,
    pub decided_by: DecidedBy,
    pub reason: String,
    pub evidence: Vec<Evidence>,
}

impl Decision {
    fn rule(flag: Flag, stale: bool, reason: &str, evidence: Vec<Evidence>) -> Self {
        Self { flag, stale, decided_by: DecidedBy::Rule, reason: reason.to_owned(), evidence }
    }
}

/// An item with what happened to it later in the run.
#[derive(Debug)]
pub struct Entry {
    pub item: Item,
    /// Later calls that opened one of its files, or the skill.
    pub opened: Vec<usize>,
    /// Later calls that name it.
    pub mentioned: Vec<usize>,
    pub in_final_message: bool,
    /// The later call that explained this skill.
    explained: Option<usize>,
    /// `None`: left to the Critic.
    pub decision: Option<Decision>,
}

impl Entry {
    pub fn was_noticed(&self) -> bool {
        self.in_final_message || !self.opened.is_empty() || !self.mentioned.is_empty()
    }

    /// A skill that was opened is at least relevant, whatever the Critic says.
    pub fn decide(&mut self, decision: Decision) {
        let is_low = matches!(decision.flag, Flag::Irrelevant | Flag::Confusing);
        self.decision = Some(match self.explained {
            Some(seq) if is_low => {
                let reason = "the skill was opened with explain_skill afterwards";
                Decision::rule(Flag::Relevant, false, reason, vec![Evidence::Call(seq)])
            }
            _ => decision,
        });
    }
}

#[derive(Debug)]
pub struct ScoredCall {
    pub seq: usize,
    pub tool: String,
    pub source: Source,
    pub kind: Kind,
    pub entries: Vec<Entry>,
}

impl ScoredCall {
    /// `U_call`, once every item has a decision.
    pub fn utility(&self) -> Option<f64> {
        let flags: Vec<Flag> = self.entries.iter().filter_map(|e| e.decision.as_ref()).map(|d| d.flag).collect();
        score::of_call(&flags)
    }

    pub fn report(&self, files: &Files<'_>) -> Value {
        let entries = self.entries.iter().enumerate();
        let items = entries.filter_map(|(rank, entry)| entry.decision.as_ref().map(|decision| (rank, entry, decision)));
        let items = items.map(|(rank, Entry { item, .. }, decision)| {
            json!({
                "rank": rank,
                "kind": item.kind,
                "ref": item.reference,
                "flag": decision.flag,
                "stale": decision.stale,
                "decided_by": decision.decided_by,
                "reason": decision.reason,
                "evidence": decision.evidence,
            })
        });
        json!({
            "seq": self.seq,
            "tool": self.tool,
            "source": self.source,
            "class": self.kind.class,
            "query": files.hide_worktree(&self.kind.query),
            "item_count": self.entries.len(),
            "utility": self.utility(),
            "items": items.collect::<Vec<_>>(),
        })
    }
}

/// `U_raw` of one source.
pub fn utility(calls: &[ScoredCall], source: Source) -> Option<f64> {
    score::mean(calls.iter().filter(|call| call.source == source).filter_map(ScoredCall::utility))
}

/// K: also empty and failed calls.
pub fn whogilty_calls(calls: &[ScoredCall]) -> usize {
    calls.iter().filter(|c| c.source == Source::Whogilty && c.kind.class == Class::Retrieval).count()
}

/// All calls with their items, decided as far as the rules go. The second value has the calls whose answer could
/// not be read.
pub fn apply(log: &RunLog, files: &Files<'_>) -> (Vec<ScoredCall>, Vec<usize>) {
    let traces: Vec<Trace> = log.calls.iter().map(|call| Trace::new(call, files)).collect();
    let mut unreadable = Vec::new();
    let calls = log.calls.iter().map(|call| {
        let kind = tools::kind(call);
        let found = items(call, kind.content, files).unwrap_or_else(|| {
            unreadable.push(call.seq);
            Vec::new()
        });
        let entries = found.into_iter().map(|item| entry(item, call, kind.content, &traces, log, files)).collect();
        ScoredCall { seq: call.seq, tool: call.tool.clone(), source: call.source, kind, entries }
    });
    (calls.collect(), unreadable)
}

/// What a call did with files and skills.
struct Trace<'a> {
    call: &'a Call,
    paths: Vec<String>,
    /// A command that could not be taken apart.
    unclear: Option<&'a str>,
    skill: Option<&'a str>,
    input: String,
}

impl<'a> Trace<'a> {
    fn new(call: &'a Call, files: &Files<'_>) -> Self {
        let (mut paths, mut unclear, mut skill) = (Vec::new(), None, None);
        if is_shell(call) {
            match shell::parts(command(call)) {
                Some(parts) => paths.extend(arguments(&parts, files).into_iter().map(|(_, path)| path)),
                None => unclear = Some(command(call)),
            }
        } else if call.source == Source::Default {
            let inputs = PATH_INPUTS.iter().filter_map(|name| call.input[*name].as_str());
            paths.extend(inputs.map(|path| files.path("", path)));
        } else if call.tool == "file_structure" {
            paths.extend(strings(&call.input["paths"]).into_iter().map(|path| files.path("", path)));
        } else if call.tool == "explain_skill" {
            skill = call.input["id"].as_str();
        }
        Self { call, paths, unclear, skill, input: call.input.to_string() }
    }

    fn opens(&self, item: &Item) -> bool {
        (item.kind == ItemKind::Skill && self.skill == Some(item.reference.as_str()))
            || item.paths.iter().any(|path| self.paths.contains(path) || self.unclear.is_some_and(|c| c.contains(path)))
    }
}

fn entry(item: Item, call: &Call, content: Content, traces: &[Trace<'_>], log: &RunLog, files: &Files<'_>) -> Entry {
    // Parallel calls did not know the result.
    let later = || traces.iter().filter(|trace| trace.call.turn > call.turn);
    let opened: Vec<usize> = later().filter(|trace| trace.opens(&item)).map(|trace| trace.call.seq).collect();
    let name = mentioned_as(&item);
    let names = |text: &str| name.is_some_and(|name| text.contains(name));
    let mentioned = later().filter(|trace| names(&trace.input)).map(|trace| trace.call.seq).collect();
    let file_name = item.paths.first().filter(|_| item.kind != ItemKind::Unit).and_then(|p| p.rsplit('/').next());
    let in_final_message = names(&log.final_message) || file_name.is_some_and(|name| log.final_message.contains(name));

    let is_file = matches!(item.kind, ItemKind::File | ItemKind::Doc);
    let path = item.reference.as_str();
    let was_created = || {
        let earlier = traces.iter().filter(|trace| trace.call.seq < call.seq);
        earlier.filter(|t| t.call.tool.eq_ignore_ascii_case("write")).any(|t| t.paths.iter().any(|p| p == path))
    };
    let decision = if is_file && files.changed.contains(path) {
        let evidence = vec![Evidence::Path(path.to_owned())];
        Some(Decision::rule(Flag::Used, false, "the file is part of the final diff", evidence))
    } else if is_file && call.source == Source::Whogilty && !files.start.contains(path) && !was_created() {
        Some(if opened.is_empty() {
            Decision::rule(Flag::Irrelevant, true, "the file does not exist, and the agent ignored it", Vec::new())
        } else {
            let evidence = opened.iter().map(|seq| Evidence::Call(*seq)).collect();
            Decision::rule(Flag::Confusing, true, "the file does not exist, but the agent tried to open it", evidence)
        })
    } else {
        None
    };
    let explained = opened.first().copied().filter(|_| item.kind == ItemKind::Skill && content != Content::Skill);
    Entry { item, opened, mentioned, in_final_message, explained, decision }
}

/// The text that shows that an item was meant.
fn mentioned_as(item: &Item) -> Option<&str> {
    let name = match item.kind {
        ItemKind::Text => return None,
        ItemKind::Node => item.reference.rsplit_once('#')?.1,
        _ => item.reference.as_str(),
    };
    // Shorter ones, and lines like `L12`, are found everywhere.
    (name.len() > 3 && !(item.kind == ItemKind::Node && name[1..].bytes().all(|b| b.is_ascii_digit()))).then_some(name)
}
