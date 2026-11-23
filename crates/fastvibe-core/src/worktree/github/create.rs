//! Create a pull request against the checkout and remotes reviewed in the form.
use super::{GitHubReference, TIMEOUT, gh_command};
use crate::worktree::{
    actions::{Revision, begin_write},
    git, stdout,
    sync::{self, PushTarget, Status},
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct PullRequestPlan {
    pub root: PathBuf,
    pub head: String,
    pub base: Option<String>,
    pub title: String,
    pub body: String,
    pub commits: usize,
    pub needs_push: bool,
    revision: Revision,
    push: PushTarget,
    base_remote: String,
    base_repository: String,
    head_repository: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDraft {
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CreatedPullRequest {
    pub number: u64,
    pub url: String,
}

#[derive(Debug)]
pub struct PullRequestCreateError {
    pub pushed: bool,
    pub message: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BranchComparison {
    pub commits: u64,
    pub files: usize,
}

fn slug(repository: &str) -> &str {
    repository
        .strip_prefix("https://github.com/")
        .unwrap_or(repository)
}

impl PullRequestPlan {
    pub fn from_status(status: &Status) -> Option<Self> {
        let revision = &status.changes.revision;
        let branch = revision.branch()?;
        revision.oid()?;
        let push = status.tracking.as_ref()?.push_target.as_ref()?;
        let base_repository = status.github_repository.as_ref()?;
        let head_repository = status.push_github_repository.as_ref()?;
        let same = base_repository.eq_ignore_ascii_case(head_repository);
        if same && status.default_branch.as_deref() == Some(&push.branch) {
            return None;
        }
        let head = super::pull_request_head(base_repository, head_repository, &push.branch)?;
        let (title, body) = suggest(
            branch,
            status.commits.iter().map(|commit| commit.subject.as_str()),
        );
        Some(Self {
            root: status.tree.root.clone(),
            head,
            base: status.default_branch.clone(),
            title,
            body,
            commits: status.commits.len(),
            needs_push: status.needs_push,
            revision: revision.clone(),
            push: push.clone(),
            base_remote: status.remote.clone()?,
            base_repository: base_repository.clone(),
            head_repository: head_repository.clone(),
        })
    }

    pub fn can_use_base(&self, branch: &str) -> bool {
        sync::valid_branch_name(branch)
            && (!self
                .base_repository
                .eq_ignore_ascii_case(&self.head_repository)
                || branch != self.push.branch)
    }

    pub fn accepts(&self, draft: &PullRequestDraft) -> bool {
        self.can_use_base(draft.base.trim())
            && !draft.title.trim().is_empty()
            && !draft.title.trim().contains(['\n', '\r', '\0'])
            && !draft.body.contains('\0')
    }

    pub fn bases(&self) -> Vec<String> {
        let prefix = format!("refs/remotes/{}/", self.base_remote);
        let refs = sync::line(
            &self.root,
            &["for-each-ref", "--format=%(refname)", &prefix],
        );
        let mut bases = self.base.iter().cloned().collect::<Vec<_>>();
        if let Ok(refs) = refs {
            for branch in refs
                .lines()
                .filter_map(|reference| reference.strip_prefix(&prefix))
            {
                if self.can_use_base(branch) && self.base.as_deref() != Some(branch) {
                    bases.push(branch.to_owned());
                }
            }
        }
        bases
    }

    pub fn comparison(&self, base: &str) -> Option<BranchComparison> {
        if !self.can_use_base(base) {
            return None;
        }
        let reference = format!("refs/remotes/{}/{base}", self.base_remote);
        let head = self.revision.oid()?;
        let range = format!("{reference}..{head}");
        let commits = sync::line(&self.root, &["rev-list", "--count", &range, "--"])
            .ok()?
            .parse()
            .ok()?;
        let compare = format!("{reference}...{head}");
        let output = stdout(
            git(
                &self.root,
                &["diff", "--name-only", "--no-ext-diff", "-z", &compare, "--"],
            )
            .ok()?,
        )
        .ok()?;
        let files = output
            .split(|b| *b == 0)
            .filter(|path| !path.is_empty())
            .count();
        Some(BranchComparison { commits, files })
    }

    pub fn create(
        &self,
        draft: &PullRequestDraft,
    ) -> Result<CreatedPullRequest, PullRequestCreateError> {
        self.create_with(draft, OsStr::new("gh"), sync::push_current)
    }

    fn create_with(
        &self,
        draft: &PullRequestDraft,
        github: &OsStr,
        push: impl FnOnce(&Path, &str, &PushTarget) -> Result<()>,
    ) -> Result<CreatedPullRequest, PullRequestCreateError> {
        let mut pushed = false;
        let result = (|| -> Result<_> {
            ensure!(self.accepts(draft), "请填写有效的目标分支和标题");
            let _guard = begin_write(&self.root)?;
            self.current_tracking()?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let auth = runtime
                .block_on(async {
                    tokio::time::timeout(
                        TIMEOUT,
                        gh_command(&self.root, github)
                            .args(["auth", "status", "--hostname", "github.com"])
                            .output(),
                    )
                    .await
                })
                .context("检查 GitHub 登录状态超时")?
                .context("无法运行 GitHub CLI")?;
            ensure!(auth.status.success(), "请先运行 gh auth login 登录 GitHub");

            let (tracking, current) = self.current_tracking()?;
            if sync::needs_push(&self.root, &tracking, &current) {
                ensure!(
                    self.needs_push,
                    "分支同步状态已变化，请重新打开表单确认推送"
                );
                push(&self.root, &tracking.branch, &current).context("推送分支失败")?;
                pushed = true;
            }
            let (_, current) = self.current_tracking()?;
            ensure!(!current.publish, "分支尚未发布，请检查推送结果");

            // Keep the Markdown body out of process arguments.
            let mut body = tempfile::tempfile()?;
            body.write_all(draft.body.as_bytes())?;
            body.rewind()?;
            let mut command = gh_command(&self.root, github);
            command
                .args([
                    "pr".to_owned(),
                    "create".to_owned(),
                    format!("--repo=github.com/{}", slug(&self.base_repository)),
                    format!("--head={}", self.head),
                    format!("--base={}", draft.base.trim()),
                    format!("--title={}", draft.title.trim()),
                    "--body-file=-".to_owned(),
                ])
                .stdin(Stdio::from(body));
            if draft.draft {
                command.arg("--draft");
            }
            let output = runtime
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(60), command.output()).await
                })
                .context("创建拉取请求超时，请先在 GitHub 确认结果")?
                .context("无法运行 GitHub CLI")?;
            if !output.status.success() {
                let diagnostic = String::from_utf8_lossy(&output.stderr);
                let message = diagnostic
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("GitHub CLI 未返回错误详情");
                anyhow::bail!(
                    "创建拉取请求失败\n{}",
                    message.chars().take(800).collect::<String>()
                );
            }
            let (number, url) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .rev()
                .filter_map(|line| GitHubReference::parse(line.trim()))
                .find_map(|reference| {
                    let repository =
                        format!("https://github.com/{}/{}", reference.owner, reference.repo);
                    (reference.pull && repository.eq_ignore_ascii_case(&self.base_repository)).then(
                        || {
                            (
                                reference.number,
                                format!("{repository}/pull/{}", reference.number),
                            )
                        },
                    )
                })
                .context("GitHub 已接收请求，未能读取链接，请到 GitHub 确认结果")?;
            Ok(CreatedPullRequest { number, url })
        })();
        result.map_err(|error| PullRequestCreateError {
            pushed,
            message: format!("{error:#}"),
        })
    }

    fn current_tracking(&self) -> Result<(sync::Tracking, PushTarget)> {
        ensure!(
            Revision::read(&self.root)? == self.revision,
            "分支或提交已变化，请重新打开表单"
        );
        let tracking = sync::tracking(&self.root)?.context("当前为分离 HEAD")?;
        let current = tracking.push_target.clone().context("没有推送目标")?;
        ensure!(
            current.remote == self.push.remote
                && current.branch == self.push.branch
                && (self.push.publish || !current.publish)
                && sync::github_remote(&self.root, Some(&self.base_remote))
                    .is_some_and(|repo| repo.eq_ignore_ascii_case(&self.base_repository))
                && sync::github_push_remote(&self.root, &current.remote)
                    .is_some_and(|repo| repo.eq_ignore_ascii_case(&self.head_repository)),
            "GitHub 仓库或推送目标已变化，请重新打开表单"
        );
        Ok((tracking, current))
    }
}

fn suggest<'a>(branch: &str, subjects: impl Iterator<Item = &'a str>) -> (String, String) {
    let subjects = subjects.collect::<Vec<_>>();
    if let [subject] = subjects.as_slice() {
        return ((*subject).to_owned(), String::new());
    }
    let name = branch.split_once('/').map_or(branch, |(_, name)| name);
    let readable = name
        .split(['-', '_'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let title = if readable.trim().is_empty() {
        branch
    } else {
        readable.trim()
    };
    let mut chars = title.chars();
    let title = chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    });
    let body = subjects
        .into_iter()
        .rev()
        .map(|subject| format!("- {subject}"))
        .collect::<Vec<_>>()
        .join("\n");
    (title, body)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{cell::Cell, fs, os::unix::fs::PermissionsExt};

    fn command(root: &Path, args: &[&str]) -> Result<()> {
        stdout(git(root, args)?)?;
        Ok(())
    }

    #[test]
    fn create_keeps_the_reviewed_fork_and_retries_after_a_successful_push() -> Result<()> {
        let checkout = tempfile::tempdir()?;
        let remote = tempfile::tempdir()?;
        let root = checkout.path();
        command(remote.path(), &["init", "--bare"])?;
        command(root, &["init", "-b", "main"])?;
        for (key, value) in [
            ("user.name", "FastVibe Test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
        ] {
            command(root, &["config", key, value])?;
        }
        command(root, &["commit", "--allow-empty", "-m", "Base"])?;
        command(
            root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/upstream/demo.git",
            ],
        )?;
        command(
            root,
            &[
                "remote",
                "add",
                "fork",
                "https://github.com/contributor/demo.git",
            ],
        )?;
        command(root, &["update-ref", "refs/remotes/origin/main", "HEAD"])?;
        command(root, &["switch", "-c", "feature/branch-panel"])?;
        command(
            root,
            &["config", "branch.feature/branch-panel.pushRemote", "fork"],
        )?;
        fs::write(root.join("panel"), "changed")?;
        command(root, &["add", "--", "panel"])?;
        command(root, &["commit", "-m", "Add panel"])?;
        command(root, &["commit", "--allow-empty", "-m", "Show checks"])?;
        let plan = PullRequestPlan::from_status(&sync::status(root)?.unwrap()).unwrap();
        assert_eq!(plan.head, "contributor:feature/branch-panel");
        assert_eq!(plan.title, "Branch panel");
        assert_eq!(plan.body, "- Add panel\n- Show checks");
        assert!(plan.needs_push);
        assert_eq!(plan.bases(), ["main"]);
        assert_eq!(
            plan.comparison("main"),
            Some(BranchComparison {
                commits: 2,
                files: 1
            })
        );
        let draft = PullRequestDraft {
            base: "main".into(),
            title: " --review title ".into(),
            body: "One line.\n\nSecond line.".into(),
            draft: true,
        };
        let gh = root.join("gh-fixture");
        fs::write(
            &gh,
            r#"#!/bin/sh
set -eu
if [ "$*" = 'auth status --hostname github.com' ]; then
  if [ -f .deny-auth ]; then exit 4; fi
  touch .authenticated
  exit 0
fi
[ -f .authenticated ]
[ "$GH_PROMPT_DISABLED" = "1" ]
printf '%s\n' "$@" > .create-args
cat > .create-body
if [ -f .fail-create ]; then
  echo 'fixture: cannot create pull request' >&2
  exit 1
fi
printf '%s\n' 'https://github.com/upstream/demo/pull/42'
"#,
        )?;
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700))?;
        fs::write(root.join(".deny-auth"), "")?;
        let denied = plan
            .create_with(&draft, gh.as_os_str(), |_, _, _| {
                anyhow::bail!("unexpected push")
            })
            .unwrap_err();
        assert!(!denied.pushed && denied.message.contains("gh auth login"));
        assert!(!root.join(".create-args").exists());
        fs::remove_file(root.join(".deny-auth"))?;
        fs::write(root.join(".fail-create"), "")?;

        let calls = Cell::new(0);
        let local_push = |directory: &Path, branch: &str, target: &PushTarget| -> Result<()> {
            calls.set(calls.get() + 1);
            assert!(directory.join(".authenticated").is_file());
            assert_eq!(branch, "feature/branch-panel");
            assert_eq!(
                (&*target.remote, &*target.branch, target.publish),
                ("fork", branch, true)
            );
            // Exercise a real push to a disposable local remote and supply its tracking ref.
            let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
            command(
                directory,
                &["push", "--", remote.path().to_str().unwrap(), &spec],
            )?;
            command(
                directory,
                &["update-ref", &format!("refs/remotes/fork/{branch}"), "HEAD"],
            )?;
            command(
                directory,
                &[
                    "branch",
                    &format!("--set-upstream-to=fork/{branch}"),
                    branch,
                ],
            )
        };
        let failure = plan
            .create_with(&draft, gh.as_os_str(), local_push)
            .unwrap_err();
        assert!(failure.pushed && failure.message.contains("cannot create pull request"));
        fs::remove_file(root.join(".fail-create"))?;
        let created = plan
            .create_with(&draft, gh.as_os_str(), local_push)
            .unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(created.number, 42);
        assert_eq!(created.url, "https://github.com/upstream/demo/pull/42");
        assert_eq!(fs::read_to_string(root.join(".create-body"))?, draft.body);
        assert_eq!(
            fs::read_to_string(root.join(".create-args"))?
                .lines()
                .collect::<Vec<_>>(),
            [
                "pr",
                "create",
                "--repo=github.com/upstream/demo",
                "--head=contributor:feature/branch-panel",
                "--base=main",
                "--title=--review title",
                "--body-file=-",
                "--draft"
            ]
        );
        fs::remove_file(root.join(".authenticated"))?;
        command(
            root,
            &["commit", "--allow-empty", "-m", "Changed after preview"],
        )?;
        let stale = plan
            .create_with(&draft, gh.as_os_str(), local_push)
            .unwrap_err();
        assert!(!stale.pushed && stale.message.contains("分支或提交已变化"));
        assert!(!root.join(".authenticated").exists());
        assert_eq!(calls.get(), 1);
        Ok(())
    }
}
