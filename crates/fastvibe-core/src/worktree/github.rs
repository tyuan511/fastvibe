//! GitHub pull request operations for the current worktree.
mod avatar;
mod branch;
mod create;
use super::sync;
use crate::{harness::model::GitEvent, repository::GitHubReference};
pub use avatar::read_avatar;
pub use branch::*;
use chrono::DateTime;
pub use create::*;
use serde::Deserialize;
use std::{
    ffi::OsStr,
    future::Future,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn pull_request_head(base_repository: &str, head_repository: &str, branch: &str) -> Option<String> {
    if base_repository.eq_ignore_ascii_case(head_repository) {
        return Some(branch.to_owned());
    }
    let (owner, _) = head_repository
        .strip_prefix("https://github.com/")?
        .split_once('/')?;
    Some(format!("{owner}:{branch}"))
}

enum QueryError {
    MissingCli,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PullRequestTarget {
    directory: PathBuf,
    branch: String,
    head_ref: String,
    repository: String,
}

impl PullRequestTarget {
    pub fn for_worktree(tree: &super::Worktree) -> Option<Self> {
        tree.oid.as_ref()?;
        Self::current(&tree.root, tree.branch.as_deref()?)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    fn current(directory: &Path, branch: &str) -> Option<Self> {
        if sync::current_branch(directory).ok()?? != branch {
            return None;
        }
        let repository = sync::project_github_repository(directory)?;
        let head_ref = sync::line(
            directory,
            &["config", "--get", &format!("branch.{branch}.merge")],
        )
        .ok()
        .and_then(|name| name.strip_prefix("refs/heads/").map(str::to_owned))
        .unwrap_or_else(|| branch.to_owned());
        Some(Self {
            directory: directory.to_owned(),
            branch: branch.to_owned(),
            head_ref,
            repository,
        })
    }

    async fn still_current(&self) -> bool {
        let target = self.clone();
        tokio::task::spawn_blocking(move || {
            Self::current(&target.directory, &target.branch).as_ref() == Some(&target)
        })
        .await
        .unwrap_or(false)
    }
}

fn gh_command(directory: &Path, executable: &OsStr) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(executable);
    command
        .current_dir(directory)
        .env_remove("GH_REPO")
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn query(directory: &Path, executable: &OsStr, fields: &str) -> Result<Output, QueryError> {
    // gh follows the current checkout's tracking branch and resolves the
    // pull request's base repository for forks.
    let mut command = gh_command(directory, executable);
    command.args(["pr", "view", "--json", fields]);
    run_query(command).await
}

async fn run_query(mut command: tokio::process::Command) -> Result<Output, QueryError> {
    tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| QueryError::Unavailable)?
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                QueryError::MissingCli
            } else {
                QueryError::Unavailable
            }
        })
}

fn read_in_background<T: Send + 'static>(
    read: impl Future<Output = T> + Send + 'static,
    unavailable: T,
) -> async_channel::Receiver<T> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = sender.try_send(unavailable);
            return;
        };
        runtime.block_on(async {
            tokio::select! {
                _ = sender.closed() => (),
                result = read => { let _ = sender.try_send(result); }
            }
        });
    });
    receiver
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PullRequestLookup {
    target: PullRequestTarget,
    started_ms: u64,
}

impl PullRequestLookup {
    pub(crate) fn for_push(directory: &Path, branch: &str, started_ms: u64) -> Option<Self> {
        Some(Self {
            target: PullRequestTarget::current(directory, branch)?,
            started_ms,
        })
    }

    pub(crate) async fn find(self, executable: &OsStr) -> Option<GitEvent> {
        let output = query(
            &self.target.directory,
            executable,
            "url,headRefName,createdAt",
        )
        .await
        .ok()?;
        if !output.status.success() {
            return None;
        }
        let event = self.decode(&output.stdout)?;
        // A tab can switch branches or remotes while the request is in flight.
        self.target.still_current().await.then_some(event)
    }

    fn decode(&self, output: &[u8]) -> Option<GitEvent> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PullRequest {
            url: String,
            head_ref_name: String,
            created_at: String,
        }
        let pr: PullRequest = serde_json::from_slice(output).ok()?;
        let created_at = DateTime::parse_from_rfc3339(&pr.created_at)
            .ok()?
            .timestamp();
        if pr.head_ref_name != self.target.head_ref
            || u64::try_from(created_at).ok()? < self.started_ms / 1000
        {
            return None;
        }
        let reference = GitHubReference::parse(&pr.url).filter(|r| r.pull)?;
        Some(GitEvent::PullRequest {
            url: format!(
                "https://github.com/{}/{}/pull/{}",
                reference.owner, reference.repo, reference.number
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lookup_only_reports_a_new_pull_request_for_the_pushed_head() {
        let lookup = PullRequestLookup {
            target: PullRequestTarget {
                directory: PathBuf::new(),
                branch: "local".into(),
                head_ref: "feature/remote".into(),
                repository: "https://github.com/branch-owner/example".into(),
            },
            started_ms: 1_767_225_600_567,
        };
        let decode = |url, branch, created_at| {
            lookup.decode(
                &serde_json::to_vec(&json!({
                    "url": url, "headRefName": branch, "createdAt": created_at
                }))
                .unwrap(),
            )
        };
        let url = "https://github.com/base-owner/example/pull/3";
        let created = "2026-01-01T00:00:00Z";
        assert_eq!(
            decode(url, "feature/remote", created),
            Some(GitEvent::PullRequest { url: url.into() }),
        );
        assert!(decode(url, "local", created).is_none());
        assert!(decode(url, "feature/remote", "2025-12-31T23:59:59Z").is_none());
        assert!(decode("https://example.org/fake/pull/3", "feature/remote", created).is_none());
        assert!(
            decode(
                "https://github.com/base-owner/example/issues/3",
                "feature/remote",
                created
            )
            .is_none()
        );
    }
}
