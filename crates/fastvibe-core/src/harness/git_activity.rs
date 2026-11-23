use super::{AgentEvent, AgentRequest, AgentRun, Harness, ToolStatus, model::*};
use crate::{
    repository::now_ms,
    worktree::{
        events::{self, Snapshot},
        github::PullRequestLookup,
    },
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

type WorktreeStates = HashMap<PathBuf, Weak<Mutex<WorktreeState>>>;

#[derive(Clone, Default)]
pub(super) struct Worktrees(Arc<Mutex<WorktreeStates>>);

impl Worktrees {
    fn bind(&self, snapshot: Snapshot, observed_ms: u64) -> Arc<Mutex<WorktreeState>> {
        let mut paths = self.0.lock().unwrap_or_else(|e| e.into_inner());
        paths.retain(|_, state| state.strong_count() != 0);
        let entry = paths.entry(snapshot.git_dir().to_owned()).or_default();
        if let Some(active) = entry.upgrade() {
            return active;
        }
        let active = Arc::new(Mutex::new(WorktreeState {
            snapshot,
            observed_ms,
            calls: ActiveCalls::default(),
        }));
        *entry = Arc::downgrade(&active);
        active
    }
}

struct WorktreeState {
    snapshot: Snapshot,
    observed_ms: u64,
    calls: ActiveCalls,
}

#[derive(Default)]
struct ActiveCalls(Vec<Weak<ActiveCall>>);

struct ActiveCall {
    run: Uuid,
    started_ms: u64,
    contested: AtomicBool,
}

impl ActiveCalls {
    fn start(&mut self, run: Uuid, started_ms: u64) -> Arc<ActiveCall> {
        self.0.retain(|call| call.strong_count() != 0);
        let call = Arc::new(ActiveCall {
            run,
            started_ms,
            contested: AtomicBool::new(false),
        });
        for other in self
            .0
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|other| other.run != run)
        {
            other.contested.store(true, Ordering::Release);
            call.contested.store(true, Ordering::Release);
        }
        self.0.push(Arc::downgrade(&call));
        call
    }
}

pub(super) fn run(
    harness: Arc<dyn Harness>,
    request: AgentRequest,
    worktrees: Worktrees,
    github: OsString,
) -> AgentRun {
    let mut observer = Observer::open(request.working_directory.clone(), worktrees);
    // Keep starting the harness and issuing commands synchronous. Only its
    // outgoing events pass through the worker that observes completed tools.
    let mut run = harness.run(request);
    let (output, receiver) = async_channel::bounded(256);
    let events = std::mem::replace(&mut run.events, receiver);
    std::thread::spawn(move || {
        while let Ok(event) = events.recv_blocking() {
            let finished = matches!(event, AgentEvent::Finished { .. });
            let observed = observer.observe(&event);
            if output.send_blocking(event).is_err() {
                return;
            }
            if let Some(observed) = observed {
                for change in observed.changes {
                    if output.send_blocking(git_event(change)).is_err() {
                        return;
                    }
                }
                if let Some(lookup) = observed.pull_request {
                    discover_pull_request(lookup, &github, output.clone());
                }
            }
            if finished {
                break;
            }
        }
    });
    run
}

fn git_event(change: GitEvent) -> AgentEvent {
    AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Git(change))))
}

fn discover_pull_request(
    lookup: PullRequestLookup,
    github: &OsStr,
    output: async_channel::Sender<AgentEvent>,
) {
    let github = github.to_owned();
    std::thread::spawn(move || {
        if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            runtime.block_on(async move {
                let change = tokio::select! {
                    _ = output.closed() => None,
                    result = lookup.find(&github) => result,
                };
                if let Some(change) = change {
                    let _ = output.send(git_event(change)).await;
                }
            });
        }
    });
}

#[derive(Hash, PartialEq, Eq)]
struct ToolKey {
    session: Option<String>,
    agent: Option<String>,
    parent: Option<String>,
    item: String,
}

enum Call {
    Started(Arc<ActiveCall>),
    Done,
}

struct Observer {
    run: Uuid,
    started_ms: u64,
    directory: PathBuf,
    worktrees: Worktrees,
    worktree: Option<Arc<Mutex<WorktreeState>>>,
    calls: HashMap<ToolKey, Call>,
    pull_requests: HashSet<String>,
}

struct Observation {
    changes: Vec<GitEvent>,
    pull_request: Option<PullRequestLookup>,
}

impl Observer {
    fn read_worktree(directory: &Path, worktrees: &Worktrees) -> Option<Arc<Mutex<WorktreeState>>> {
        let observed_ms = now_ms();
        let snapshot = Snapshot::read(directory)?;
        Some(worktrees.bind(snapshot, observed_ms))
    }

    fn open(directory: PathBuf, worktrees: Worktrees) -> Self {
        let started_ms = now_ms();
        let worktree = Self::read_worktree(&directory, &worktrees);
        Self {
            run: Uuid::new_v4(),
            started_ms,
            directory,
            worktrees,
            worktree,
            calls: HashMap::new(),
            pull_requests: HashSet::new(),
        }
    }

    fn observe(&mut self, event: &AgentEvent) -> Option<Observation> {
        let AgentEvent::Normalized(event) = event else {
            return None;
        };
        let Change::Tool(tool) = &event.change else {
            return None;
        };
        if !matches!(
            tool.kind,
            ToolKind::Command | ToolKind::FileChange | ToolKind::Other
        ) {
            return None;
        }
        let key = ToolKey {
            session: event.scope.session_id.clone(),
            agent: event.scope.distinct_agent().map(str::to_owned),
            parent: event.scope.parent_tool_use_id.clone(),
            item: tool.id.clone(),
        };
        if matches!(self.calls.get(&key), Some(Call::Done)) {
            return None;
        }
        let running = matches!(tool.status, ToolStatus::Pending | ToolStatus::Running);
        let Some(worktree) = &self.worktree else {
            if !running {
                self.calls.insert(key, Call::Done);
                self.worktree = Self::read_worktree(&self.directory, &self.worktrees);
            }
            return None;
        };
        let mut state = worktree.lock().unwrap_or_else(|e| e.into_inner());
        let started = tool.started_at_ms.unwrap_or(state.observed_ms);
        let call = self
            .calls
            .entry(key)
            .or_insert_with(|| Call::Started(state.calls.start(self.run, started)));
        if running {
            return None;
        }
        let Call::Started(call) = std::mem::replace(call, Call::Done) else {
            return None;
        };
        let observed_ms = now_ms();
        let started = call.started_ms.max(state.observed_ms);
        let (baseline, mut changes) = events::observe(&self.directory, &state.snapshot, started)?;
        let branch = baseline.branch().map(str::to_owned);
        state.snapshot = baseline;
        state.observed_ms = observed_ms;
        if call.contested.load(Ordering::Acquire) {
            return None;
        }
        drop(state);
        let pr = [tool.combined_output.as_deref(), tool.stdout.as_deref()]
            .into_iter()
            .flatten()
            .chain(tool.output.iter().rev().filter_map(|block| match block {
                ContentBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            }))
            .find_map(events::pull_request);
        let pull_request =
            if pr.is_none() && changes.iter().any(|e| matches!(e, GitEvent::Push { .. })) {
                branch.as_deref().and_then(|branch| {
                    PullRequestLookup::for_push(&self.directory, branch, self.started_ms)
                })
            } else {
                None
            };
        if let Some(GitEvent::PullRequest { url }) = pr
            && self.pull_requests.insert(url.clone())
        {
            changes.push(GitEvent::PullRequest { url });
        }
        Some(Observation {
            changes,
            pull_request,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    mod remote;

    #[test]
    fn only_overlapping_calls_owned_by_different_runs_are_contested() {
        let (first_run, second_run) = (Uuid::new_v4(), Uuid::new_v4());
        let mut calls = ActiveCalls::default();
        let first = calls.start(first_run, 0);
        let same = calls.start(first_run, 1);
        assert!(!first.contested.load(Ordering::Acquire));
        assert!(!same.contested.load(Ordering::Acquire));
        let concurrent = calls.start(second_run, 2);
        assert!(first.contested.load(Ordering::Acquire));
        assert!(same.contested.load(Ordering::Acquire));
        assert!(concurrent.contested.load(Ordering::Acquire));
        drop((first, same, concurrent));
        let next = calls.start(second_run, 3);
        assert!(!next.contested.load(Ordering::Acquire));
    }
}
