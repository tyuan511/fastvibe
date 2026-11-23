//! Read-only observations of repository changes made during a tool call.
use super::{actions::Revision, git, stdout, sync};
use crate::{
    harness::model::{GitCommit, GitEvent},
    repository::github_references,
};
use anyhow::Result;
use std::path::Path;

const COMMIT_SCAN_LIMIT: &str = "200";
const VISIBLE_COMMITS: usize = 3;
const OUTPUT_SCAN_LIMIT: usize = 1024 * 1024;

fn new_commits(
    directory: &Path,
    before: &Snapshot,
    after: &Snapshot,
    started_ms: u64,
) -> Result<Vec<GitCommit>> {
    let from = before.revision.oid();
    let Some(to) = after.revision.oid().filter(|to| Some(*to) != from) else {
        return Ok(vec![]);
    };
    let range = from.map_or_else(|| to.to_owned(), |from| format!("{from}..{to}"));
    let data = stdout(git(
        directory,
        &[
            "log",
            "--no-show-signature",
            "--encoding=UTF-8",
            "-n",
            COMMIT_SCAN_LIMIT,
            "-z",
            "--format=%H%x00%ct%x00%s",
            &range,
            "--",
        ],
    )?)?;
    let fields: Vec<_> = data.split(|b| *b == 0).collect();
    let mut commits = Vec::new();
    for [oid, time, subject] in fields.as_chunks::<3>().0 {
        let seconds = std::str::from_utf8(time)?.parse::<u64>()?;
        if seconds >= started_ms / 1000 {
            commits.push(GitCommit {
                oid: std::str::from_utf8(oid)?.to_owned(),
                subject: String::from_utf8_lossy(subject).into_owned(),
            });
        }
    }
    Ok(commits)
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    revision: Revision,
    upstream: Option<Upstream>,
}

#[derive(Clone, PartialEq, Eq)]
struct Upstream {
    name: String,
    oid: String,
}

impl Snapshot {
    pub(crate) fn read(directory: &Path) -> Option<Self> {
        // Capture only refs at submission time. Git status would scan the
        // tracked worktree before the harness could start.
        let revision = Revision::read(directory).ok()?;
        let upstream = revision.branch().and_then(|_| {
            let name = sync::line(directory, &["rev-parse", "--abbrev-ref", "@{upstream}"]).ok()?;
            let oid = sync::line(directory, &["rev-parse", "--verify", "@{upstream}"]).ok()?;
            Some(Upstream { name, oid })
        });
        Some(Self { revision, upstream })
    }

    pub(crate) fn git_dir(&self) -> &Path {
        self.revision.git_dir()
    }

    pub(crate) fn branch(&self) -> Option<&str> {
        self.revision.branch()
    }

    fn divergence(&self, directory: &Path) -> Option<(u64, u64)> {
        let range = format!("{}...{}", self.revision.oid()?, self.upstream.as_ref()?.oid);
        let result = sync::line(
            directory,
            &["rev-list", "--left-right", "--count", &range, "--"],
        )
        .ok()?;
        let (ahead, behind) = result.split_once('\t')?;
        Some((ahead.parse().ok()?, behind.parse().ok()?))
    }
}

fn pushed(
    directory: &Path,
    before: &Snapshot,
    after: &Snapshot,
    new: &[GitCommit],
) -> Option<GitEvent> {
    let tracked = after.upstream.as_ref()?;
    if before.upstream.as_ref() == Some(tracked) {
        return None;
    }
    let upstream = tracked.name.clone();
    let same_branch = before.revision.branch() == after.revision.branch();
    let count = if same_branch
        && before
            .upstream
            .as_ref()
            .is_some_and(|before| before.name == upstream)
    {
        let (ahead_before, behind_before) = before.divergence(directory)?;
        let (ahead_after, behind_after) = after.divergence(directory)?;
        let count = ahead_before
            .saturating_add(new.len() as u64)
            .saturating_sub(ahead_after);
        // A pull or reset can lower the ahead count without publishing anything.
        (count > 0 && behind_after <= behind_before).then_some(count)?
    } else {
        let status = sync::status(directory).ok().flatten();
        let published = status
            .iter()
            .flat_map(|s| &s.commits)
            .filter(|commit| {
                commit.pushed && (same_branch || new.iter().any(|c| c.oid == commit.oid))
            })
            .count() as u64;
        if same_branch && published == 0 {
            new.len() as u64
        } else {
            published
        }
    };
    (count > 0 || same_branch).then_some(GitEvent::Push { upstream, count })
}

pub(crate) fn pull_request(output: &str) -> Option<GitEvent> {
    let start = output.len().saturating_sub(OUTPUT_SCAN_LIMIT);
    let output = &output[output.ceil_char_boundary(start)..];
    let pr = github_references(output).find(|reference| reference.pull)?;
    Some(GitEvent::PullRequest {
        url: format!(
            "https://github.com/{}/{}/pull/{}",
            pr.owner, pr.repo, pr.number
        ),
    })
}

pub(crate) fn observe(
    directory: &Path,
    before: &Snapshot,
    started_ms: u64,
) -> Option<(Snapshot, Vec<GitEvent>)> {
    let after = Snapshot::read(directory).filter(|v| v.git_dir() == before.git_dir())?;
    let mut events = Vec::new();
    if let (Some(old), Some(branch)) = (before.revision.branch(), after.revision.branch())
        && old != branch
    {
        events.push(GitEvent::Branch {
            branch: branch.to_owned(),
        });
    }
    let commits = new_commits(directory, before, &after, started_ms).unwrap_or_default();
    let push = pushed(directory, before, &after, &commits);
    if !commits.is_empty() {
        let mut commits = commits;
        let more = commits.len().saturating_sub(VISIBLE_COMMITS);
        commits.truncate(VISIBLE_COMMITS);
        events.push(GitEvent::Commit { commits, more });
    }
    events.extend(push);
    Some((after, events))
}
