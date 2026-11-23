//! Pull requests and checks displayed by the branch popover.
use super::{PullRequestTarget, QueryError, gh_command, query, read_in_background, run_query};
use crate::{repository::GitHubReference, worktree::sync::Status};
use chrono::DateTime;
use serde_json::Value;
use std::{collections::HashMap, ffi::OsStr, process::Output, sync::Arc, time::Duration};

const FIELDS: &str = "url,title,state,isDraft,headRefName,baseRefName,reviewDecision,mergeStateStatus,mergeable,statusCheckRollup,author,additions,deletions,changedFiles,createdAt,updatedAt,mergedAt,closedAt";
const LIST_FIELDS: &str = "url,title,state,isDraft,headRefName,statusCheckRollup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PullRequestState {
    pub fn is_live(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchPullRequest {
    pub reference: GitHubReference,
    pub state: PullRequestState,
    pub title: String,
    pub failing: bool,
}

pub type BranchPullRequests = HashMap<String, BranchPullRequest>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckOutcome {
    Failed,
    Pending,
    Passed,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CheckRun {
    pub name: String,
    pub outcome: CheckOutcome,
    pub url: Option<String>,
    pub started_ms: Option<u64>,
    pub completed_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Draft,
    Conflicts,
    ChecksFailing,
    ReviewRequired,
    Approved,
    ChangesRequested,
    ChecksPending,
    Ready,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PullRequestAuthor {
    pub login: String,
    pub name: Option<String>,
    pub bot: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub url: String,
    pub number: u64,
    pub title: String,
    pub state: PullRequestState,
    pub head: String,
    pub base: String,
    pub review: Option<ReviewStatus>,
    pub decision: Option<ReviewStatus>,
    pub conflicting: bool,
    pub created_ms: Option<u64>,
    pub settled_ms: Option<u64>,
    pub checks: Vec<CheckRun>,
    pub author: Option<PullRequestAuthor>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
}

impl PullRequest {
    pub fn check_outcome(&self) -> Option<CheckOutcome> {
        self.checks.iter().map(|run| run.outcome).min()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullRequestRead {
    Found(Arc<PullRequest>),
    Absent,
    MissingCli,
    SignedOut,
    Unavailable,
    Stale,
}

impl PullRequestRead {
    pub fn next_refresh(&self) -> Duration {
        Duration::from_secs(match self {
            Self::Stale => 5,
            Self::Found(pr) if pr.check_outcome() == Some(CheckOutcome::Pending) => 60,
            _ => 300,
        })
    }
}

impl PullRequestTarget {
    pub fn from_status(status: &Status) -> Option<Self> {
        let branch = status.tree.branch.as_ref()?.clone();
        if status.unborn {
            return None;
        }
        Some(Self {
            directory: status.tree.root.clone(),
            repository: status.github_repository.clone()?,
            head_ref: status
                .tracking
                .as_ref()
                .and_then(|tracking| tracking.remote_branch.clone())
                .unwrap_or_else(|| branch.clone()),
            branch,
        })
    }

    pub fn read(self) -> async_channel::Receiver<PullRequestRead> {
        read_in_background(
            self.read_with(OsStr::new("gh")),
            PullRequestRead::Unavailable,
        )
    }

    pub fn list_branches(self) -> async_channel::Receiver<Option<BranchPullRequests>> {
        read_in_background(self.list_with(OsStr::new("gh")), None)
    }

    async fn list_with(self, executable: &OsStr) -> Option<BranchPullRequests> {
        // Repo identity is explicit so switching the branch during the query has no effect.
        let repo = self.repository.strip_prefix("https://")?;
        let mut command = gh_command(&self.directory, executable);
        command.args([
            "pr",
            "list",
            "--repo",
            repo,
            "--state",
            "all",
            "--limit",
            "50",
            "--json",
            LIST_FIELDS,
        ]);
        let output = run_query(command).await.ok()?;
        if !output.status.success() {
            return None;
        }
        let value = serde_json::from_slice(&output.stdout).ok()?;
        branch_requests(&value, &self.repository)
    }

    async fn read_with(self, executable: &OsStr) -> PullRequestRead {
        if !self.still_current().await {
            return PullRequestRead::Stale;
        }
        let result = match query(&self.directory, executable, FIELDS).await {
            Ok(output) => decode(&output, &self.head_ref),
            Err(QueryError::MissingCli) => PullRequestRead::MissingCli,
            Err(QueryError::Unavailable) => PullRequestRead::Unavailable,
        };
        if self.still_current().await {
            result
        } else {
            PullRequestRead::Stale
        }
    }
}

/// The sidebar can inspect recorded PRs after their worktree has been removed.
pub fn read_pull_request(
    reference: GitHubReference,
) -> async_channel::Receiver<Option<Arc<PullRequest>>> {
    read_in_background(read_by_reference(reference, OsStr::new("gh")), None)
}

async fn read_by_reference(
    reference: GitHubReference,
    executable: &OsStr,
) -> Option<Arc<PullRequest>> {
    let url = reference.url();
    let validated =
        GitHubReference::parse(&url).filter(|parsed| parsed.pull && *parsed == reference)?;
    let mut command = gh_command(&std::env::temp_dir(), executable);
    command.args(["pr", "view", &url, "--json", FIELDS]);
    let output = run_query(command).await.ok()?;
    if !output.status.success() {
        return None;
    }
    let value = serde_json::from_slice(&output.stdout).ok()?;
    let pr = parse(&value, text(&value, "headRefName"))?;
    pr.url
        .eq_ignore_ascii_case(&validated.url())
        .then(|| Arc::new(pr))
}

/// The GitHub compare page for the configured push destination, including fork heads.
pub fn compare_url(status: &Status) -> Option<String> {
    let repository = status.github_repository.as_deref()?;
    let base = status.default_branch.as_deref()?;
    let target = status.tracking.as_ref()?.push_target.as_ref()?;
    let head_repository = status.push_github_repository.as_deref()?;
    if target.publish || (repository.eq_ignore_ascii_case(head_repository) && target.branch == base)
    {
        return None;
    }
    let head = super::pull_request_head(repository, head_repository, &target.branch)?;
    let mut url = url::Url::parse(repository).ok()?;
    url.path_segments_mut()
        .ok()?
        .extend(["compare", &format!("{base}...{head}")]);
    url.query_pairs_mut().append_pair("expand", "1");
    Some(url.to_string())
}

fn decode(output: &Output, head: &str) -> PullRequestRead {
    if !output.status.success() {
        let diagnostic = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        return if output.status.code() == Some(4) || diagnostic.contains("gh auth login") {
            PullRequestRead::SignedOut
        } else if diagnostic.contains("no pull request found")
            || diagnostic.contains("no pull requests found")
            || diagnostic.contains("must first push")
        {
            PullRequestRead::Absent
        } else {
            PullRequestRead::Unavailable
        };
    }
    serde_json::from_slice(&output.stdout)
        .ok()
        .and_then(|value| parse(&value, head))
        .map_or(PullRequestRead::Unavailable, |pr| {
            PullRequestRead::Found(Arc::new(pr))
        })
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn timestamp(value: &Value, key: &str) -> Option<u64> {
    u64::try_from(
        DateTime::parse_from_rfc3339(text(value, key))
            .ok()?
            .timestamp_millis(),
    )
    .ok()
    .filter(|ms| *ms > 0)
}

fn https_link(value: &Value, key: &str) -> Option<String> {
    let url = url::Url::parse(text(value, key)).ok()?;
    (url.scheme() == "https" && url.username().is_empty() && url.password().is_none())
        .then(|| url.to_string())
}

fn check_run(value: &Value) -> Option<CheckRun> {
    value.as_object()?;
    let context = value["__typename"] == "StatusContext"
        || (value.get("status").is_none() && value.get("state").is_some());
    let (name, outcome, url, started_ms) = if context {
        let name = value["context"].as_str().unwrap_or("status").to_owned();
        let outcome = match text(value, "state") {
            "SUCCESS" => CheckOutcome::Passed,
            "FAILURE" | "ERROR" => CheckOutcome::Failed,
            _ => CheckOutcome::Pending,
        };
        (
            name,
            outcome,
            https_link(value, "targetUrl"),
            timestamp(value, "createdAt"),
        )
    } else {
        let name = value["name"].as_str().unwrap_or("check");
        let workflow = text(value, "workflowName");
        let name = if workflow.is_empty() || workflow == name {
            name.to_owned()
        } else {
            format!("{workflow} / {name}")
        };
        let outcome = match (text(value, "status"), text(value, "conclusion")) {
            ("COMPLETED", "SUCCESS" | "NEUTRAL" | "SKIPPED") => CheckOutcome::Passed,
            ("COMPLETED", conclusion) if !conclusion.is_empty() => CheckOutcome::Failed,
            _ => CheckOutcome::Pending,
        };
        (
            name,
            outcome,
            https_link(value, "detailsUrl"),
            timestamp(value, "startedAt"),
        )
    };
    Some(CheckRun {
        name,
        outcome,
        url,
        started_ms,
        completed_ms: timestamp(value, "completedAt"),
    })
}

fn state(value: &Value) -> PullRequestState {
    match text(value, "state") {
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        _ if value["isDraft"] == true => PullRequestState::Draft,
        _ => PullRequestState::Open,
    }
}

fn checks(value: &Value) -> impl Iterator<Item = CheckRun> {
    value["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(check_run)
}

fn branch_requests(value: &Value, repository: &str) -> Option<BranchPullRequests> {
    let mut entries = BranchPullRequests::new();
    for item in value.as_array()? {
        let head = text(item, "headRefName");
        if head.is_empty() {
            continue;
        }
        let Some(reference) = GitHubReference::parse(text(item, "url")).filter(|reference| {
            reference.pull
                && repository.eq_ignore_ascii_case(&format!(
                    "https://github.com/{}/{}",
                    reference.owner, reference.repo
                ))
        }) else {
            continue;
        };
        let state = state(item);
        if entries
            .get(head)
            .is_some_and(|previous| previous.state.is_live() || !state.is_live())
        {
            continue;
        }
        entries.insert(
            head.to_owned(),
            BranchPullRequest {
                reference,
                state,
                title: text(item, "title").to_owned(),
                failing: state.is_live()
                    && checks(item).any(|check| check.outcome == CheckOutcome::Failed),
            },
        );
    }
    Some(entries)
}

fn parse(value: &Value, head: &str) -> Option<PullRequest> {
    if text(value, "headRefName") != head {
        return None;
    }
    let reference = GitHubReference::parse(text(value, "url")).filter(|r| r.pull)?;
    let state = state(value);
    let mut checks = checks(value).collect::<Vec<_>>();
    checks.sort_by_cached_key(|run| (run.outcome, run.name.to_lowercase()));
    let from_checks = checks.first().map(|check| check.outcome);
    let decision = match text(value, "reviewDecision") {
        "REVIEW_REQUIRED" => Some(ReviewStatus::ReviewRequired),
        "APPROVED" => Some(ReviewStatus::Approved),
        "CHANGES_REQUESTED" => Some(ReviewStatus::ChangesRequested),
        _ => None,
    };
    let merge_state = text(value, "mergeStateStatus");
    let conflicting = merge_state == "DIRTY" || text(value, "mergeable") == "CONFLICTING";
    let review = match (state, conflicting, from_checks) {
        (PullRequestState::Merged | PullRequestState::Closed, ..) => None,
        (PullRequestState::Draft, ..) => Some(ReviewStatus::Draft),
        (_, true, _) => Some(ReviewStatus::Conflicts),
        (_, _, Some(CheckOutcome::Failed)) => Some(ReviewStatus::ChecksFailing),
        _ if decision.is_some() => decision,
        (_, _, Some(CheckOutcome::Pending)) => Some(ReviewStatus::ChecksPending),
        _ if matches!(merge_state, "CLEAN" | "HAS_HOOKS" | "UNSTABLE") => Some(ReviewStatus::Ready),
        _ => None,
    };
    let settled_ms = match state {
        PullRequestState::Merged => timestamp(value, "mergedAt"),
        PullRequestState::Closed => timestamp(value, "closedAt"),
        _ => None,
    }
    .or_else(|| {
        matches!(state, PullRequestState::Merged | PullRequestState::Closed)
            .then(|| timestamp(value, "updatedAt"))
            .flatten()
    });
    let author = &value["author"];
    let login = text(author, "login");
    let name = text(author, "name").trim();
    Some(PullRequest {
        url: reference.url(),
        number: reference.number,
        title: text(value, "title").to_owned(),
        state,
        head: head.to_owned(),
        base: text(value, "baseRefName").to_owned(),
        review,
        decision,
        conflicting,
        created_ms: timestamp(value, "createdAt"),
        settled_ms,
        checks,
        author: (!login.is_empty()).then(|| PullRequestAuthor {
            login: login.to_owned(),
            name: (!name.is_empty() && name != login).then(|| name.to_owned()),
            bot: author["is_bot"]
                .as_bool()
                .or_else(|| author["isBot"].as_bool())
                == Some(true),
        }),
        additions: value["additions"].as_u64().unwrap_or_default(),
        deletions: value["deletions"].as_u64().unwrap_or_default(),
        changed_files: value["changedFiles"].as_u64().unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn branch_index_keeps_the_first_live_request_then_the_first_finished_request() {
        let values = json!([
            {"url":"https://github.com/team/repo/pull/8", "headRefName":"feature", "state":"CLOSED"},
            {"url":"https://github.com/team/repo/pull/7", "headRefName":"feature", "state":"OPEN", "isDraft":true,
             "statusCheckRollup":[{"context":"Build", "state":"FAILURE"}]},
            {"url":"https://github.com/team/repo/pull/6", "headRefName":"feature", "state":"OPEN"},
            {"url":"https://github.com/team/repo/pull/5", "headRefName":"cleanup", "state":"MERGED",
             "statusCheckRollup":[{"context":"Build", "state":"FAILURE"}]},
            {"url":"https://github.com/team/repo/pull/4", "headRefName":"cleanup", "state":"CLOSED"},
            {"url":"https://github.com/elsewhere/repo/pull/3", "headRefName":"another", "state":"OPEN"}
        ]);
        let branches = branch_requests(&values, "https://github.com/team/Repo").unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(branches["feature"].reference.number, 7);
        assert_eq!(branches["feature"].state, PullRequestState::Draft);
        assert!(branches["feature"].failing);
        assert_eq!(branches["cleanup"].reference.number, 5);
        assert!(!branches["cleanup"].failing);
        assert!(branch_requests(&json!({}), "https://github.com/team/repo").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn sidebar_lookups_pin_the_repository_and_the_recorded_url() -> anyhow::Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let folder = tempfile::tempdir()?;
        let executable = folder.path().join("gh-fixture");
        fs::write(
            &executable,
            r#"#!/bin/sh
set -eu
[ "$GH_HOST" = github.com ]
case "$1 $2 $3 $4" in
  'pr list --repo github.com/team/repo')
    [ "$5 $6 $7 $8 $9" = '--state all --limit 50 --json' ]
    printf '%s\n' '[{"url":"https://github.com/team/repo/pull/9","headRefName":"ready","state":"OPEN"}]' ;;
  'pr view https://github.com/team/repo/pull/9 --json')
    printf '%s\n' '{"url":"https://github.com/team/repo/pull/9","headRefName":"ready","state":"MERGED"}' ;;
  'pr view https://github.com/team/repo/pull/10 --json')
    printf '%s\n' '{"url":"https://github.com/team/repo/pull/9","headRefName":"ready","state":"MERGED"}' ;;
  *) exit 2 ;;
esac
"#,
        )?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        let target = PullRequestTarget {
            directory: folder.path().to_owned(),
            repository: "https://github.com/team/repo".into(),
            branch: "different-branch".into(),
            head_ref: "different-branch".into(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let branches = runtime
            .block_on(target.list_with(executable.as_os_str()))
            .unwrap();
        let reference = branches["ready"].reference.clone();
        let details = runtime
            .block_on(read_by_reference(reference, executable.as_os_str()))
            .unwrap();
        assert_eq!(details.state, PullRequestState::Merged);
        let wrong = GitHubReference::parse("https://github.com/team/repo/pull/10").unwrap();
        assert!(
            runtime
                .block_on(read_by_reference(wrong, executable.as_os_str()))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn checks_follow_github_outcomes_and_the_branch_waiting_priority() {
        let mut raw = json!({
            "headRefName": "feature/x", "baseRefName": "main",
            "url": "https://github.com/upstream/demo/pull/42",
            "title": "Fix rendering", "state": "OPEN",
            "author": {"login": "build-bot", "name": "Build Bot", "is_bot": true},
            "additions": 150, "deletions": 23, "changedFiles": 7,
            "createdAt": "2026-01-01T00:00:00Z",
            "reviewDecision": "REVIEW_REQUIRED", "mergeStateStatus": "BLOCKED",
            "statusCheckRollup": [
                {"name": "fmt", "workflowName": "Checks", "status": "COMPLETED", "conclusion": "SKIPPED",
                 "startedAt": "2026-01-01T00:00:00Z", "completedAt": "2026-01-01T00:00:02Z"},
                {"name": "build", "status": "QUEUED", "startedAt": "0001-01-01T00:00:00Z",
                 "detailsUrl": "https://user@example.org/check"},
                {"__typename": "StatusContext", "context": "lint", "state": "ERROR",
                 "targetUrl": "https://github.com/upstream/demo/actions/runs/10"}
            ]
        });
        let pr = parse(&raw, "feature/x").unwrap();
        assert_eq!(pr.number, 42);
        assert_eq!(pr.review, Some(ReviewStatus::ChecksFailing));
        assert_eq!(pr.decision, Some(ReviewStatus::ReviewRequired));
        assert_eq!(pr.head, "feature/x");
        assert_eq!(pr.created_ms, Some(1_767_225_600_000));
        assert_eq!((pr.additions, pr.deletions, pr.changed_files), (150, 23, 7));
        assert_eq!(
            pr.author.as_ref().unwrap().name.as_deref(),
            Some("Build Bot")
        );
        assert!(pr.author.as_ref().unwrap().bot);
        let names: Vec<_> = pr
            .checks
            .iter()
            .map(|check| (check.name.as_str(), check.outcome))
            .collect();
        assert_eq!(
            names,
            [
                ("lint", CheckOutcome::Failed),
                ("build", CheckOutcome::Pending),
                ("Checks / fmt", CheckOutcome::Passed),
            ]
        );
        assert!(pr.checks[0].url.is_some());
        assert!(pr.checks[1].url.is_none());
        assert!(pr.checks[1].started_ms.is_none());
        assert_eq!(
            pr.checks[2].completed_ms.unwrap() - pr.checks[2].started_ms.unwrap(),
            2000
        );
        assert_eq!(
            PullRequestRead::Found(Arc::new(pr)).next_refresh(),
            Duration::from_secs(300)
        );

        raw["statusCheckRollup"].as_array_mut().unwrap().pop();
        let pr = parse(&raw, "feature/x").unwrap();
        assert_eq!(pr.review, Some(ReviewStatus::ReviewRequired));
        assert_eq!(
            PullRequestRead::Found(Arc::new(pr)).next_refresh(),
            Duration::from_secs(60)
        );
        raw["mergeable"] = json!("CONFLICTING");
        assert_eq!(
            parse(&raw, "feature/x").unwrap().review,
            Some(ReviewStatus::Conflicts)
        );
        raw["isDraft"] = json!(true);
        assert_eq!(
            parse(&raw, "feature/x").unwrap().review,
            Some(ReviewStatus::Draft)
        );
        raw["state"] = json!("MERGED");
        raw["updatedAt"] = json!("2026-01-01T00:00:02Z");
        let merged = parse(&raw, "feature/x").unwrap();
        assert_eq!(merged.state, PullRequestState::Merged);
        assert_eq!(merged.review, None);
        assert_eq!(merged.settled_ms, Some(1_767_225_602_000));
        assert!(parse(&raw, "feature/y").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn branch_read_matches_the_checkout_and_compare_uses_the_push_remote() -> anyhow::Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let repository = tempfile::tempdir()?;
        let directory = repository.path();
        let git = |args: &[&str]| -> anyhow::Result<()> {
            let output = std::process::Command::new("git")
                .current_dir(directory)
                .args(args)
                .output()?;
            anyhow::ensure!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(())
        };
        git(&["init", "-b", "main"])?;
        git(&[
            "-c",
            "user.name=FastVibe",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Base",
        ])?;
        git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/upstream/demo.git",
        ])?;
        git(&[
            "remote",
            "add",
            "fork",
            "https://github.com/contributor/demo.git",
        ])?;
        git(&["switch", "-c", "feature/x"])?;
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"])?;
        git(&["update-ref", "refs/remotes/origin/feature/x", "HEAD"])?;
        git(&["branch", "--set-upstream-to=origin/feature/x"])?;
        git(&["config", "branch.feature/x.pushRemote", "fork"])?;
        let status = super::super::sync::status(directory)?.unwrap();
        assert_eq!(
            compare_url(&status).as_deref(),
            Some(
                "https://github.com/upstream/demo/compare/main...contributor:feature%2Fx?expand=1"
            )
        );
        let target = PullRequestTarget::from_status(&status).unwrap();
        assert_eq!(
            PullRequestTarget::for_worktree(&status.tree).as_ref(),
            Some(&target)
        );
        let gh = directory.join("gh-fixture");
        fs::write(directory.join(".reader-fields"), FIELDS)?;
        fs::write(
            &gh,
            r#"#!/bin/sh
[ "$*" = "pr view --json $(cat .reader-fields)" ] || exit 3
touch .reader-called
case "$(cat .reader-state)" in
  absent) echo "no pull requests found for branch feature/x" >&2; exit 1 ;;
  signed-out) exit 4 ;;
  unavailable) exit 1 ;;
  switch) git switch --quiet main || exit 2 ;;
esac
echo '{"url":"https://github.com/upstream/demo/pull/42","title":"Fix rendering","headRefName":"feature/x","state":"OPEN"}'
"#,
        )?;
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let read = || runtime.block_on(target.clone().read_with(gh.as_os_str()));
        fs::write(directory.join(".reader-state"), "present")?;
        assert!(matches!(read(), PullRequestRead::Found(pr) if pr.number == 42));
        for (mode, expected) in [
            ("absent", PullRequestRead::Absent),
            ("signed-out", PullRequestRead::SignedOut),
            ("unavailable", PullRequestRead::Unavailable),
        ] {
            fs::write(directory.join(".reader-state"), mode)?;
            assert_eq!(read(), expected);
        }
        fs::write(directory.join(".reader-state"), "switch")?;
        assert_eq!(read(), PullRequestRead::Stale);
        fs::remove_file(directory.join(".reader-called"))?;
        assert_eq!(read(), PullRequestRead::Stale);
        assert!(!directory.join(".reader-called").exists());
        git(&["switch", "feature/x"])?;
        fs::write(directory.join(".reader-state"), "present")?;
        assert!(matches!(read(), PullRequestRead::Found(pr) if pr.number == 42));
        Ok(())
    }
}
