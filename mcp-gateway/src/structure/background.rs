//! Step 4 of indexing: describes and embeds the pending nodes while the tools already answer.
//! One process of a database works at a time, held by a lock in the database that expires.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::bail;
use tokio::task::JoinSet;
use tracing::warn;
use uuid::Uuid;

use super::models::ModelError;
use super::store::PendingNode;
use super::texts::{cut, Description};
use super::{lock, Project};

/// Nodes that are described and embedded together; also the texts of one request to the embedding model.
const BATCH: usize = 32;

/// Whether this process works in the background.
#[derive(Default)]
pub struct Worker {
    running: bool,
    /// A call has saved new nodes since the work started.
    again: bool,
}

/// Starts the work unless it runs already; then it looks for new nodes once more.
pub fn start(project: &Arc<Project>) {
    if project.models.none() {
        return;
    }
    {
        let mut worker = lock(&project.worker);
        if worker.running {
            worker.again = true;
            return;
        }
        worker.running = true;
    }
    let project = project.clone();
    tokio::spawn(async move {
        loop {
            // In its own task, so a panic does not leave `running` set.
            match tokio::spawn(run(project.clone())).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => warn!("indexing stopped, the next call continues: {e:#}"),
                Err(e) => warn!("indexing failed: {e}"),
            }
            let mut worker = lock(&project.worker);
            if !std::mem::take(&mut worker.again) {
                worker.running = false;
                break;
            }
        }
    });
}

#[cfg(test)]
pub fn is_running(project: &Project) -> bool {
    lock(&project.worker).running
}

/// The lock in the database. It is released also when the work is cancelled because the session ends.
struct Lease {
    project: Arc<Project>,
    owner: String,
}

impl Lease {
    async fn take(project: &Arc<Project>) -> anyhow::Result<Option<Self>> {
        let lease = Self { project: project.clone(), owner: Uuid::new_v4().to_string() };
        Ok(lease.hold().await?.then_some(lease))
    }

    /// Before every request: the lock lasts longer than one request.
    async fn renew(&self) -> anyhow::Result<()> {
        if !self.hold().await? {
            bail!("another gateway has taken over");
        }
        Ok(())
    }

    async fn hold(&self) -> anyhow::Result<bool> {
        let (owner, time) = (self.owner.clone(), self.project.model_timeout * 2);
        self.project.blocking(move |p| p.database.with(|store| store.take_background(&owner, time))).await
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // If this fails, the lock expires.
        let _ = self.project.database.with(|store| store.release_background(&self.owner));
    }
}

/// A pending node with the texts for the models.
struct Job {
    node: PendingNode,
    description: Description,
    place: String,
    summary: String,
    described: bool,
    embedded: bool,
}

async fn run(project: Arc<Project>) -> anyhow::Result<()> {
    if pending(&project).await?.is_empty() {
        return Ok(());
    }
    let Some(lease) = Lease::take(&project).await? else { return Ok(()) };
    // A node that failed is tried again by the next run, not by this one.
    let mut tried: HashSet<PendingNode> = HashSet::new();
    loop {
        // Again after the last one: other calls and processes add nodes meanwhile.
        let mut files: Vec<(String, Vec<PendingNode>)> = Vec::new();
        for node in pending(&project).await? {
            if !tried.insert(node.clone()) {
                continue;
            }
            match files.last_mut().filter(|(path, _)| *path == node.source_id) {
                Some((_, nodes)) => nodes.push(node),
                None => files.push((node.source_id.clone(), vec![node])),
            }
        }
        if files.is_empty() {
            return Ok(());
        }
        let mut waiting = Vec::new();
        for (path, nodes) in files {
            waiting.extend(project.blocking(move |p| p.jobs(&path, nodes)).await?);
            while waiting.len() >= BATCH {
                let rest = waiting.split_off(BATCH);
                finish(&lease, std::mem::replace(&mut waiting, rest)).await?;
            }
        }
        finish(&lease, waiting).await?;
    }
}

async fn pending(project: &Arc<Project>) -> anyhow::Result<Vec<PendingNode>> {
    project.blocking(|p| p.database.with(|store| store.pending(&p.models))).await
}

impl Project {
    /// Reads the file again: its source is not stored. Nodes that are gone or have changed have no job.
    fn jobs(&self, path: &str, nodes: Vec<PendingNode>) -> anyhow::Result<Vec<Job>> {
        let indexer = self.indexer();
        // Also removes a file that must not be sent to a model any more.
        if let Err(e) = indexer.refresh(path) {
            warn!("{path} is not indexed: {e:#}");
            return Ok(Vec::new());
        }
        let blocks = indexer.stored_blocks(path)?.into_iter();
        let mut blocks: HashMap<(String, usize), _> =
            blocks.map(|b| ((b.node.hash.clone(), b.node.position.offset), b.texts)).collect();
        let mut wanted: HashMap<String, PendingNode> = nodes.into_iter().map(|n| (n.id.clone(), n)).collect();
        let mut jobs = Vec::new();
        for stored in self.database.with(|store| store.nodes(path))? {
            let Some(node) = wanted.remove(&stored.id).filter(|n| n.hash == stored.hash) else { continue };
            let Some(texts) = blocks.remove(&(stored.hash, stored.position.offset)) else { continue };
            jobs.push(Job {
                node,
                description: texts.description,
                place: texts.place,
                summary: stored.summary,
                described: stored.described,
                embedded: stored.embedded,
            });
        }
        Ok(jobs)
    }
}

/// Describes, embeds and saves the nodes. An error if a model does not answer. The nodes are embedded even if their
/// descriptions failed, so they can be found.
async fn finish(lease: &Lease, mut jobs: Vec<Job>) -> anyhow::Result<()> {
    if jobs.is_empty() {
        return Ok(());
    }
    let described = describe(lease, &mut jobs).await;
    embed(lease, &jobs).await?;
    described
}

async fn describe(lease: &Lease, jobs: &mut [Job]) -> anyhow::Result<()> {
    let project = &lease.project;
    let Some(describer) = &project.describer else { return Ok(()) };

    // Equal blocks are described once.
    let mut inputs: HashMap<String, (String, Vec<usize>)> = HashMap::new();
    let mut own = Vec::new();
    for (i, job) in jobs.iter().enumerate().filter(|(_, job)| !job.described) {
        match &job.description {
            Description::Own(text) => own.push((i, cut(text, project.summary_max_length).to_owned())),
            Description::Ask(input) => {
                inputs.entry(describer.key(input)).or_insert_with(|| (input.clone(), Vec::new())).1.push(i)
            }
        }
    }
    for (i, summary) in own {
        save_summary(project, &mut jobs[i], summary).await?;
    }

    let mut waiting = inputs.into_iter();
    let mut requests = JoinSet::new();
    let mut stopped = None;
    loop {
        while stopped.is_none() && requests.len() < describer.concurrency {
            let Some((key, (input, indexes))) = waiting.next() else { break };
            let cached = key.clone();
            let cached = project.blocking(move |p| p.database.with(|store| store.description(&cached))).await?;
            if let Some(summary) = cached {
                for i in indexes {
                    save_summary(project, &mut jobs[i], summary.clone()).await?;
                }
                continue;
            }
            lease.renew().await?;
            let describer = describer.clone();
            requests.spawn(async move { (key, indexes, describer.describe(&input).await) });
        }
        let Some(answer) = requests.join_next().await else { break };
        let (key, indexes, result) = answer?;
        match result {
            Ok(summary) => {
                let saved = summary.clone();
                project.blocking(move |p| p.database.with(|store| store.save_description(&key, &saved))).await?;
                for i in indexes {
                    save_summary(project, &mut jobs[i], summary.clone()).await?;
                }
            }
            Err(ModelError::Rejected(reason)) => {
                warn!("a block of {} is not described: {reason}", jobs[indexes[0]].node.source_id)
            }
            Err(ModelError::Unavailable(reason)) => stopped = Some(reason),
        }
    }
    stopped.map_or(Ok(()), |reason| Err(anyhow::anyhow!(reason)))
}

async fn save_summary(project: &Arc<Project>, job: &mut Job, summary: String) -> anyhow::Result<()> {
    job.embedded &= job.summary == summary;
    job.summary = summary.clone();
    job.described = true;
    let node = job.node.clone();
    project.blocking(move |p| p.database.with(|store| store.set_summary(&node.id, &node.hash, &summary))).await
}

async fn embed(lease: &Lease, jobs: &[Job]) -> anyhow::Result<()> {
    let Some(embedder) = &lease.project.embedder else { return Ok(()) };
    let jobs: Vec<&Job> = jobs.iter().filter(|job| !job.embedded).collect();
    if jobs.is_empty() {
        return Ok(());
    }
    let passages: Vec<String> = jobs.iter().map(|job| embedder.passage(&job.place, &job.summary)).collect();
    let texts: Vec<&str> = passages.iter().map(String::as_str).collect();
    lease.renew().await?;
    match embedder.embed(&texts).await {
        Ok(vectors) => return save_vectors(&lease.project, &jobs, vectors).await,
        Err(ModelError::Unavailable(reason)) => bail!(reason),
        Err(ModelError::Rejected(reason)) if jobs.len() == 1 => {
            warn!("a block of {} is not embedded: {reason}", jobs[0].node.source_id);
            return Ok(());
        }
        Err(ModelError::Rejected(_)) => {}
    }
    // One text may be the reason; the others must not wait for it.
    for (job, text) in jobs.iter().zip(texts) {
        lease.renew().await?;
        match embedder.embed(&[text]).await {
            Ok(vectors) => save_vectors(&lease.project, &[job], vectors).await?,
            Err(ModelError::Unavailable(reason)) => bail!(reason),
            Err(ModelError::Rejected(reason)) => {
                warn!("a block of {} is not embedded: {reason}", job.node.source_id)
            }
        }
    }
    Ok(())
}

async fn save_vectors(project: &Arc<Project>, jobs: &[&Job], vectors: Vec<Vec<f32>>) -> anyhow::Result<()> {
    let rows: Vec<_> = jobs.iter().zip(vectors).map(|(j, v)| (j.node.clone(), j.summary.clone(), v)).collect();
    let save = move |p: &Project| {
        let rows: Vec<_> =
            rows.iter().map(|(n, s, v)| (n.id.as_str(), n.hash.as_str(), s.as_str(), v.as_slice())).collect();
        p.database.with(|store| store.set_vectors(&p.models, &rows))
    };
    project.blocking(save).await
}
