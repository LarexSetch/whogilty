//! Checks a graph change without an agent: queries of earlier runs go to the current graph and to a changed copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::api::Api;
use crate::config::{Config, Project};
use crate::folder::create_private_dir;
use crate::graph::{self, Docker};
use crate::items::of_whogilty;
use crate::process::Stop;
use crate::tools::Content;

const MAX_TASKS: usize = 5;
/// With fewer tasks the result is weak.
const ENOUGH_TASKS: usize = 3;
/// Other thresholds that are tried, as a difference to the configured one.
const THRESHOLD_STEPS: [f64; 3] = [-0.05, 0.05, 0.10];
/// Smaller improvements of the noise can be chance.
const CLEARLY_LESS_NOISE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Normal,
    Weak,
    NotChecked,
}

/// Kind and id, path or name, as in the report of a run.
type Key = (String, String);

/// Path, parameters, and how the items of the answer are found.
type Request<'a> = (&'static str, Vec<(&'static str, &'a str)>, Content);

/// A used item that only one of the two graphs returns.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub task: String,
    pub tool: String,
    pub query: String,
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
}

/// Returned items that were irrelevant or confusing.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Noise {
    pub before: usize,
    pub after: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Replay {
    pub confidence: Confidence,
    /// Ids of the tasks, newest evaluation first.
    pub tasks: Vec<String>,
    pub queries: usize,
    pub lost: Vec<Difference>,
    pub gained: Vec<Difference>,
    pub noise: Noise,
    /// Only with enough tasks, and if another threshold is clearly better for the changed graph.
    pub suggestion: Option<Suggestion>,
}

/// What the repeated queries return with one threshold.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Hits {
    pub used: usize,
    pub noise: usize,
    /// All items, also those the old runs did not judge.
    pub items: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Suggestion {
    pub threshold: f64,
    pub now: Hits,
    pub then: Hits,
}

impl Hits {
    /// Whether these are clearly better than `now`, if no used item is lost.
    fn are_better_than(&self, now: &Hits) -> bool {
        // More results find more by chance, so they must not become many more.
        let finds_more = self.used > now.used && self.noise <= now.noise && self.items * 5 <= now.items * 6;
        let less = now.noise.saturating_sub(self.noise);
        finds_more || (less >= CLEARLY_LESS_NOISE && less * 5 >= now.noise)
    }
}

impl Replay {
    fn new(past: &[Past]) -> Self {
        let confidence = match past.len() {
            0 => Confidence::NotChecked,
            n if n < ENOUGH_TASKS => Confidence::Weak,
            _ => Confidence::Normal,
        };
        Self {
            confidence,
            tasks: past.iter().map(|p| p.task.clone()).collect(),
            queries: past.iter().map(|p| p.queries.len()).sum(),
            lost: Vec::new(),
            gained: Vec::new(),
            noise: Noise::default(),
            suggestion: None,
        }
    }

    pub fn is_refused(&self) -> bool {
        !self.lost.is_empty()
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        // Writing into a string cannot fail.
        let _ = self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) -> std::fmt::Result {
        if self.confidence == Confidence::NotChecked {
            return writeln!(out, "Not checked: no evaluated task has queries to repeat.");
        }
        writeln!(out, "Result: {}", if self.is_refused() { "refused, used items are lost" } else { "nothing is lost" })?;
        let weak = if self.confidence == Confidence::Weak { " (weak: few tasks)" } else { "" };
        writeln!(out, "Checked: {} queries of {} tasks{weak}", self.queries, self.tasks.len())?;
        writeln!(out, "Irrelevant or confusing items: {} before, {} after", self.noise.before, self.noise.after)?;
        for (title, list) in [("Lost", &self.lost), ("Gained", &self.gained)] {
            writeln!(out, "{title}: {}", list.len())?;
            for d in list {
                writeln!(out, "  {} {} - {} \"{}\" (task {})", d.kind, d.reference, d.tool, d.query, d.task)?;
            }
        }
        if let Some(Suggestion { threshold, now, then }) = &self.suggestion {
            writeln!(
                out,
                "Suggestion: similarityThreshold {threshold} finds {} used and {} useless of {} items, now {}, {} and {}. \
                 It belongs to all projects of the backend.",
                then.used, then.noise, then.items, now.used, now.noise, now.items
            )?;
        }
        Ok(())
    }
}

/// The queries of one evaluated task.
struct Past {
    task: String,
    queries: Vec<Query>,
}

struct Query {
    tool: String,
    text: String,
    used: BTreeSet<Key>,
    noise: BTreeSet<Key>,
}

impl Query {
    /// `None` if the call cannot be repeated or has no items to compare.
    fn of_call(call: &Value) -> Option<Self> {
        let tool = call["tool"].as_str().filter(|_| call["source"] == "whogilty")?;
        let mut flags: BTreeMap<&str, BTreeSet<Key>> = BTreeMap::new();
        for item in call["items"].as_array()? {
            let key = (item["kind"].as_str()?.to_owned(), item["ref"].as_str()?.to_owned());
            flags.entry(item["flag"].as_str()?).or_default().insert(key);
        }
        if flags.is_empty() {
            return None;
        }
        let mut take = |flag: &str| flags.remove(flag).unwrap_or_default();
        let used = take("used");
        let mut noise = take("irrelevant");
        noise.append(&mut take("confusing"));
        let query = Self { tool: tool.to_owned(), text: call["query"].as_str()?.to_owned(), used, noise };
        query.request().is_some().then_some(query)
    }

    /// The request the gateway makes for this call.
    fn request(&self) -> Option<Request<'_>> {
        // A long query was saved without its end.
        let (text, is_cut) = self.text.strip_suffix('…').map_or((self.text.as_str(), false), |text| (text, true));
        let (path, params, content) = match self.tool.as_str() {
            "contextualize" => ("/api/contextualize", vec![("query", text)], Content::Context),
            // Without a query it lists all skills.
            "search_skills" if text.is_empty() => return Some(("/api/skill", Vec::new(), Content::SkillList)),
            "search_skills" => ("/api/skill", vec![("query", text)], Content::SkillList),
            "expand_file" => {
                let mut ids: Vec<_> = text.split_whitespace().map(|id| ("id", id)).collect();
                if is_cut {
                    ids.pop();
                }
                ("/api/expand/file", ids, Content::ExpandedFiles)
            }
            _ => return None,
        };
        let is_empty = params.is_empty() || params.iter().any(|(_, value)| value.trim().is_empty());
        (!is_empty).then_some((path, params, content))
    }

    /// Whether the threshold has an influence on the answer.
    fn is_search(&self) -> bool {
        matches!(self.tool.as_str(), "contextualize" | "search_skills")
    }

    async fn ask(&self, api: &Api) -> Result<BTreeSet<Key>> {
        let (path, params, content) = self.request().context("the query cannot be repeated")?;
        // Not found: the graph has none of the files.
        let Some(answer) = api.find(path, &params).await? else { return Ok(BTreeSet::new()) };
        let items = of_whogilty(content, &answer);
        Ok(items.into_iter().map(|item| (item.kind.label().to_owned(), item.reference)).collect())
    }
}

/// Compares the current graph of the project with a copy that has the `ops`. `except`: the task the change is made for.
/// The real graph is only read.
pub async fn replay(
    config: &Config,
    docker: &Docker,
    project: &Project,
    ops: &[Value],
    except: Option<&str>,
    stop: &Stop,
) -> Result<Replay> {
    let api = Api::new(project)?;
    let past = stop.or(past(&api, except)).await.context("reading the earlier evaluations")?;
    if past.is_empty() {
        return Ok(Replay::new(&past));
    }
    create_private_dir(&config.work_dir)?;
    let id = Uuid::new_v4().to_string();
    let folder = config.work_dir.canonicalize()?.join(format!("replay-{id}"));
    create_private_dir(&folder)?;
    let result = async {
        let (before, after) = start_both(config, docker, project, &api, &id, &folder, stop).await?;
        stop.or(after.mutate(ops)).await.context("applying the ops to the copy")?;
        let mut result = stop.or(compare(&past, &before, &after, &project.repo)).await?;
        if result.confidence == Confidence::Normal && !result.is_refused() {
            // The replay itself has its result already.
            match suggest(config, docker, project, &past, &after, &id, &folder, stop).await {
                Ok(suggestion) => result.suggestion = suggestion,
                Err(e) => tracing::warn!("trying other thresholds: {e:#}"),
            }
            stop.check()?;
        }
        Ok(result)
    };
    let result: Result<Replay> = result.await;

    // Problems are only logged: they must not hide the result.
    if let Err(e) = docker.remove(&id, &folder.join("backend.log")).await {
        tracing::error!("removing the isolated backends: {e:#}");
    }
    // After an error only the log stays.
    let leftovers = if result.is_ok() { vec![folder.clone()] } else { vec![folder.join("before"), folder.join("after")] };
    for path in leftovers.iter().filter(|path| path.exists()) {
        if let Err(e) = std::fs::remove_dir_all(path) {
            tracing::error!("removing {}: {e}", path.display());
        }
    }
    result.with_context(|| format!("replay failed, its files are in {}", folder.display()))
}

/// Two backends with the same copy of the current graph. One after the other: a container that Docker is just
/// creating must not be left behind when the other one fails.
async fn start_both(
    config: &Config,
    docker: &Docker,
    project: &Project,
    api: &Api,
    id: &str,
    folder: &Path,
    stop: &Stop,
) -> Result<(Api, Api)> {
    let (before, after) = (folder.join("before"), folder.join("after"));
    create_private_dir(&before)?;
    create_private_dir(&after)?;
    let database = before.join(graph::DATABASE);
    stop.or(api.download_graph(&database)).await.context("loading the current graph")?;
    // Copied before a backend opens it, so both start with the same content.
    std::fs::copy(&database, after.join(graph::DATABASE))?;
    let start = async |folder: &Path| {
        let token = graph::new_token();
        graph::write_backend_config(folder, &token, project.similarity_threshold)?;
        let url = docker.start(&config.backend_image, id, folder, stop).await?;
        Api::isolated(url, token)
    };
    Ok((start(&before).await?, start(&after).await?))
}

async fn compare(past: &[Past], before: &Api, after: &Api, repo: &Path) -> Result<Replay> {
    let mut result = Replay::new(past);
    for Past { task, queries } in past {
        for query in queries {
            let (old, new) = tokio::try_join!(query.ask(before), query.ask(after))
                .with_context(|| format!("repeating {} \"{}\"", query.tool, query.text))?;
            let difference = |(kind, reference): &Key| Difference {
                task: task.clone(),
                tool: query.tool.clone(),
                query: query.text.clone(),
                kind: kind.clone(),
                reference: reference.clone(),
            };
            let only_in = |a: &BTreeSet<Key>, b: &BTreeSet<Key>| -> Vec<Key> {
                query.used.iter().filter(|key| a.contains(*key) && !b.contains(*key)).cloned().collect()
            };
            result.lost.extend(only_in(&old, &new).iter().filter(|key| !is_deleted(repo, key)).map(difference));
            result.gained.extend(only_in(&new, &old).iter().map(difference));
            result.noise.before += query.noise.intersection(&old).count();
            result.noise.after += query.noise.intersection(&new).count();
        }
    }
    Ok(result)
}

/// Asks the changed graph again with other thresholds, one backend after the other.
#[allow(clippy::too_many_arguments)]
async fn suggest(
    config: &Config,
    docker: &Docker,
    project: &Project,
    past: &[Past],
    after: &Api,
    id: &str,
    folder: &Path,
    stop: &Stop,
) -> Result<Option<Suggestion>> {
    if !past.iter().flat_map(|p| &p.queries).any(Query::is_search) {
        return Ok(None);
    }
    let (used_now, now) = stop.or(hits(past, after, &project.repo)).await?;
    let mut best: Option<Suggestion> = None;
    for step in THRESHOLD_STEPS {
        // Without the rest of the binary fraction, because a person will copy it.
        let threshold = ((project.similarity_threshold + step) * 100.0).round() / 100.0;
        if !(-1.0..=1.0).contains(&threshold) {
            continue;
        }
        // Each backend needs memory for its own model.
        docker.remove(id, &folder.join("backend.log")).await?;
        let data = folder.join("after");
        let token = graph::new_token();
        graph::write_backend_config(&data, &token, threshold)?;
        let url = docker.start(&config.backend_image, id, &data, stop).await?;
        let (used, then) = stop.or(hits(past, &Api::isolated(url, token)?, &project.repo)).await?;
        let is_best = best.as_ref().is_none_or(|best| (then.used, best.then.noise) > (best.then.used, then.noise));
        if used.is_superset(&used_now) && then.are_better_than(&now) && is_best {
            best = Some(Suggestion { threshold, now: now.clone(), then });
        }
    }
    Ok(best)
}

/// The used items that still exist, by the position of their query, and the numbers of all items.
async fn hits(past: &[Past], api: &Api, repo: &Path) -> Result<(BTreeSet<(usize, Key)>, Hits)> {
    let (mut used, mut hits) = (BTreeSet::new(), Hits::default());
    for (index, query) in past.iter().flat_map(|p| &p.queries).enumerate() {
        let found = query.ask(api).await?;
        hits.items += found.len();
        hits.noise += query.noise.intersection(&found).count();
        let existing = query.used.intersection(&found).filter(|key| !is_deleted(repo, key));
        used.extend(existing.map(|key| (index, key.clone())));
    }
    hits.used = used.len();
    Ok((used, hits))
}

/// A file or document that is no longer in the folder of the repository.
fn is_deleted(repo: &Path, (kind, reference): &Key) -> bool {
    matches!(kind.as_str(), "file" | "doc") && !repo.join(reference).exists()
}

/// The last scored run B of the newest evaluated tasks, if its result can be trusted.
async fn past(api: &Api, except: Option<&str>) -> Result<Vec<Past>> {
    let mut evaluations = api.evaluations().await?;
    let text = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_owned();
    evaluations.sort_by_key(|evaluation| std::cmp::Reverse(text(evaluation, "created_at")));
    let mut past: Vec<Past> = Vec::new();
    for evaluation in &evaluations {
        let task = text(evaluation, "task_id");
        if except == Some(task.as_str()) || past.iter().any(|p| p.task == task) {
            continue;
        }
        let runs = evaluation["runs"].as_array().into_iter().flatten();
        let scored = runs.filter(|run| {
            run["arm"] == "whogilty" && run["score"].is_number() && run["metrics"]["contaminated"].is_null()
        });
        let Some(last) = scored.max_by_key(|run| run["iteration"].as_u64()) else { continue };
        let run = api.run(&text(evaluation, "id"), &text(last, "id")).await?;
        let queries: Vec<Query> = run["calls"].as_array().into_iter().flatten().filter_map(Query::of_call).collect();
        if queries.is_empty() {
            continue;
        }
        past.push(Past { task, queries });
        if past.len() == MAX_TASKS {
            break;
        }
    }
    Ok(past)
}
