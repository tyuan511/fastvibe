//! One pull request lookup per checkout shown in a window.
mod avatar;

use super::*;
use fastvibe_core::{
    repository::GitHubReference,
    worktree::{
        Worktree,
        github::{
            BranchPullRequest, BranchPullRequests, PullRequest, PullRequestRead, PullRequestTarget,
            read_pull_request,
        },
    },
};
use std::{sync::Arc, time::Instant};

#[derive(Clone, PartialEq, Eq)]
pub(in crate::ui) struct Revision {
    oid: Option<String>,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
}

impl From<&Worktree> for Revision {
    fn from(tree: &Worktree) -> Self {
        Self {
            oid: tree.oid.clone(),
            upstream: tree.upstream.clone(),
            ahead: tree.ahead,
            behind: tree.behind,
        }
    }
}

pub(in crate::ui) struct Entry {
    revision: Revision,
    pub read: Option<PullRequestRead>,
    pub update_failed: bool,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(in crate::ui) struct PullRequests {
    entries: HashMap<PullRequestTarget, Entry>,
    indexes: HashMap<String, RepoIndex>,
    references: HashMap<String, ReferenceEntry>,
    pending: HashMap<String, Task<()>>,
    avatars: avatar::Avatars,
}

struct RepoIndex {
    source: PullRequestTarget,
    branches: Option<BranchPullRequests>,
    task: Option<Task<()>>,
}

struct ReferenceEntry {
    at: Instant,
    value: Option<Arc<PullRequest>>,
}

impl PullRequests {
    pub fn entry(&self, target: &PullRequestTarget) -> Option<&Entry> {
        self.entries.get(target)
    }

    pub fn show(&mut self, visible: HashMap<PullRequestTarget, Revision>, cx: &mut Context<Self>) {
        self.show_indexes(visible.keys(), cx);
        self.entries
            .retain(|target, _| visible.contains_key(target));
        for (target, revision) in visible {
            let entry = self.entries.entry(target.clone()).or_insert_with(|| Entry {
                revision: revision.clone(),
                read: None,
                update_failed: false,
                task: None,
            });
            if entry.revision != revision || entry.task.is_none() && entry.read.is_none() {
                entry.revision = revision;
                self.refresh(&target, cx);
            }
        }
    }

    pub fn refresh_directory(&mut self, directory: &Path, cx: &mut Context<Self>) {
        let targets = self
            .entries
            .keys()
            .filter(|target| target.directory() == directory)
            .cloned()
            .collect::<Vec<_>>();
        let repos = targets
            .iter()
            .map(|target| target.repository().to_ascii_lowercase())
            .collect::<HashSet<_>>();
        for repo in repos {
            self.refresh_index(repo, cx);
        }
        for target in targets {
            self.refresh(&target, cx);
        }
    }

    pub fn refresh(&mut self, target: &PullRequestTarget, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get_mut(target) else {
            return;
        };
        let target = target.clone();
        entry.task = Some(cx.spawn(async move |store, cx| {
            loop {
                let result = target
                    .clone()
                    .read()
                    .recv()
                    .await
                    .unwrap_or(PullRequestRead::Unavailable);
                let delay = result.next_refresh();
                let found = store
                    .update(cx, |store, cx| {
                        let Some(entry) = store.entries.get_mut(&target) else {
                            return false;
                        };
                        let failed = result == PullRequestRead::Unavailable;
                        let changed = entry.update_failed != failed;
                        entry.update_failed = failed;
                        if (!failed || entry.read.is_none()) && entry.read.as_ref() != Some(&result)
                        {
                            entry.read = Some(result);
                            cx.notify();
                        } else if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !found {
                    break;
                }
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    fn show_indexes<'a>(
        &mut self,
        targets: impl Iterator<Item = &'a PullRequestTarget>,
        cx: &mut Context<Self>,
    ) {
        let mut repos: HashMap<String, Vec<&PullRequestTarget>> = HashMap::new();
        for target in targets {
            repos
                .entry(target.repository().to_ascii_lowercase())
                .or_default()
                .push(target);
        }
        for (repo, index) in &mut self.indexes {
            if !repos.contains_key(repo) {
                index.task = None;
            }
        }
        for (repo, targets) in repos {
            let index = self
                .indexes
                .entry(repo.clone())
                .or_insert_with(|| RepoIndex {
                    source: targets[0].clone(),
                    branches: None,
                    task: None,
                });
            if !targets
                .iter()
                .any(|target| target.directory() == index.source.directory())
            {
                index.source = targets[0].clone();
                index.task = None;
            }
            if index.task.is_none() {
                self.refresh_index(repo, cx);
            }
        }
    }

    fn refresh_index(&mut self, repo: String, cx: &mut Context<Self>) {
        let Some(index) = self.indexes.get_mut(&repo) else {
            return;
        };
        let target = index.source.clone();
        index.task = Some(cx.spawn(async move |store, cx| {
            loop {
                let listed = target.clone().list_branches().recv().await.ok().flatten();
                let delay = store.update(cx, |store, cx| {
                    if let Some(index) = store.indexes.get_mut(&repo)
                        && listed.is_some()
                        && index.branches != listed
                    {
                        index.branches = listed;
                        cx.notify();
                    }
                    store
                        .entries
                        .iter()
                        .filter(|(target, _)| target.repository().eq_ignore_ascii_case(&repo))
                        .filter_map(|(_, entry)| {
                            entry.read.as_ref().map(PullRequestRead::next_refresh)
                        })
                        .min()
                        .unwrap_or(Duration::from_secs(300))
                        .max(Duration::from_secs(60))
                });
                let Ok(delay) = delay else { break };
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    pub fn for_branch(&self, repository: &str, branch: &str) -> Option<&BranchPullRequest> {
        self.indexes
            .get(&repository.to_ascii_lowercase())?
            .branches
            .as_ref()?
            .get(branch)
    }

    pub fn listed(&self, reference: &GitHubReference) -> Option<&BranchPullRequest> {
        let repo = format!("https://github.com/{}/{}", reference.owner, reference.repo)
            .to_ascii_lowercase();
        self.indexes
            .get(&repo)?
            .branches
            .as_ref()?
            .values()
            .find(|pr| pr.reference.number == reference.number)
    }

    pub fn detail(&self, reference: &GitHubReference) -> Option<&PullRequest> {
        self.detail_snapshot(reference).map(Arc::as_ref)
    }

    pub fn detail_snapshot(&self, reference: &GitHubReference) -> Option<&Arc<PullRequest>> {
        let url = reference.url().to_ascii_lowercase();
        self.current_detail(&url)
            .or_else(|| self.references.get(&url)?.value.as_ref())
    }

    fn current_detail(&self, url: &str) -> Option<&Arc<PullRequest>> {
        self.entries.values().find_map(|entry| match &entry.read {
            Some(PullRequestRead::Found(pr)) if pr.url.eq_ignore_ascii_case(url) => Some(pr),
            _ => None,
        })
    }

    pub fn loading_detail(&self, reference: &GitHubReference) -> bool {
        self.pending
            .contains_key(&reference.url().to_ascii_lowercase())
    }

    pub fn load_detail(&mut self, reference: GitHubReference, cx: &mut Context<Self>) {
        let url = reference.url().to_ascii_lowercase();
        if self.pending.contains_key(&url)
            || self.current_detail(&url).is_some()
            || self
                .references
                .get(&url)
                .is_some_and(|entry| entry.at.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        let job = cx.spawn({
            let url = url.clone();
            async move |store, cx| {
                let result = read_pull_request(reference).recv().await.ok().flatten();
                let _ = store.update(cx, |store, cx| {
                    store.pending.remove(&url);
                    let previous = store
                        .references
                        .remove(&url)
                        .and_then(|previous| previous.value);
                    if store.references.len() >= 128
                        && let Some(oldest) = store
                            .references
                            .iter()
                            .min_by_key(|(_, entry)| entry.at)
                            .map(|(key, _)| key.clone())
                    {
                        store.references.remove(&oldest);
                    }
                    store.references.insert(
                        url,
                        ReferenceEntry {
                            at: Instant::now(),
                            value: result.or(previous),
                        },
                    );
                    cx.notify();
                });
            }
        });
        self.pending.insert(url, job);
        cx.notify();
    }
}
