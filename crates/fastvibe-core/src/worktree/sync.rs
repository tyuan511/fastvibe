//! Local Git data and explicit network operations for the composer branch panel.
use super::{Worktree, actions::begin_write, browser, git, inspect, stdout};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub remote: String,
    pub branch: String,
    pub publish: bool,
}

#[derive(Debug, Clone)]
pub struct Tracking {
    pub branch: String,
    pub upstream: Option<String>,
    upstream_ref: Option<String>,
    pub(super) remote_branch: Option<String>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    pub push_target: Option<PushTarget>,
    pub pushable: bool,
}
#[derive(Debug)]
pub struct LocalBranch {
    pub name: String,
    pub committed_ms: Option<u64>,
    pub worktree: Option<PathBuf>,
}
#[derive(Debug)]
pub struct Commit {
    pub oid: String,
    pub subject: String,
    pub authored_ms: u64,
    pub pushed: bool,
}
#[derive(Debug)]
pub struct Status {
    pub tree: Worktree,
    pub tracking: Option<Tracking>,
    pub remote: Option<String>,
    pub github_repository: Option<String>,
    pub(super) push_github_repository: Option<String>,
    pub(super) needs_push: bool,
    pub default_branch: Option<String>,
    pub last_fetched_ms: Option<u64>,
    pub branches: Vec<LocalBranch>,
    pub changes: browser::Changes,
    pub commits: Vec<Commit>,
    pub unborn: bool,
}
pub(super) fn line(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(stdout(git(root, args)?)?)?)
}
/// Read the local branch without inspecting the working files. Detached HEAD has no branch.
pub fn current_branch(root: &Path) -> Result<Option<String>> {
    let output = git(root, &["symbolic-ref", "-q", "HEAD"])?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    Ok(String::from_utf8(stdout(output)?)?
        .strip_prefix("refs/heads/")
        .map(str::to_owned))
}
#[derive(Default)]
struct Remotes {
    names: Vec<String>,
    config: HashMap<String, String>,
}
impl Remotes {
    fn read(root: &Path) -> Result<Self> {
        let names = line(root, &["remote"])?
            .lines()
            .map(str::to_owned)
            .collect();
        let out = git(
            root,
            &[
                "config",
                "--null",
                "--get-regexp",
                r"^(branch\..*\.(remote|merge|pushremote)|remote\.pushdefault|remote\..*\.mirror|push\.default)$",
            ],
        )?;
        let mut config = HashMap::new();
        if out.status.code() != Some(1) {
            for field in stdout(out)?.split(|b| *b == 0) {
                if let Some((key, value)) = std::str::from_utf8(field)
                    .ok()
                    .and_then(|s| s.split_once('\n'))
                {
                    config.insert(key.to_owned(), value.to_owned());
                }
            }
        }
        Ok(Self { names, config })
    }
    fn branch_remote(&self, branch: &str) -> Option<&str> {
        self.config
            .get(&format!("branch.{branch}.remote"))
            .map(String::as_str)
    }
    fn preferred(&self, branch: Option<&str>) -> Option<&str> {
        branch
            .and_then(|b| self.branch_remote(b))
            .and_then(|r| self.names.iter().find(|name| *name == r))
            .or_else(|| self.names.iter().find(|r| *r == "origin"))
            .or_else(|| (self.names.len() == 1).then(|| &self.names[0]))
            .map(String::as_str)
    }
    fn target(&self, branch: &str) -> Option<PushTarget> {
        let get = |key: &str| self.config.get(key).map(String::as_str);
        let upstream = self.branch_remote(branch);
        let remote = get(&format!("branch.{branch}.pushremote"))
            .or_else(|| get("remote.pushdefault"))
            .or(upstream)
            .or_else(|| self.preferred(None))?;
        if remote == "."
            || remote.starts_with('-')
            || !self.names.iter().any(|r| r == remote)
            || get(&format!("remote.{remote}.mirror"))
                .is_some_and(|v| matches!(v.to_lowercase().as_str(), "true" | "yes" | "on" | "1"))
        {
            return None;
        }
        let merge = self.merge_branch(branch);
        let destination = match (
            upstream == Some(remote),
            merge,
            get("push.default").unwrap_or("simple"),
        ) {
            (_, _, "nothing") => return None,
            (true, Some(name), "upstream" | "tracking") => name,
            (true, Some(name), mode) if name != branch && mode != "current" => return None,
            _ => branch,
        };
        Some(PushTarget {
            remote: remote.into(),
            branch: destination.into(),
            publish: upstream.is_none(),
        })
    }
    fn merge_branch(&self, branch: &str) -> Option<&str> {
        self.config
            .get(&format!("branch.{branch}.merge"))?
            .strip_prefix("refs/heads/")
    }
    fn tracking(&self, root: &Path, branch: &str) -> Result<Tracking> {
        let fields = line(
            root,
            &[
                "for-each-ref",
                "--format=%(upstream:short)%00%(upstream)",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        let upstream = fields
            .split_once('\0')
            .filter(|(short, _)| !short.is_empty());
        let mut divergence = None;
        if let Some((_, full)) = upstream {
            let count = git(
                root,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("HEAD...{full}"),
                    "--",
                ],
            )?;
            if count.status.success() {
                let values = String::from_utf8(stdout(count)?)?;
                let (ahead, behind) = values.split_once('\t').context("Git 未返回上游计数")?;
                divergence = Some((ahead.parse()?, behind.trim().parse()?));
            }
        }
        let push_target = self.target(branch);
        Ok(Tracking {
            branch: branch.into(),
            upstream: upstream.map(|(s, _)| s.into()),
            upstream_ref: upstream.map(|(_, full)| full.into()),
            remote_branch: self.merge_branch(branch).map(str::to_owned),
            ahead: divergence.map(|v| v.0),
            behind: divergence.map(|v| v.1),
            pushable: push_target.as_ref().is_some_and(|p| !p.publish),
            push_target,
        })
    }
}
pub fn tracking(root: &Path) -> Result<Option<Tracking>> {
    let Some(branch) = current_branch(root)? else {
        return Ok(None);
    };
    Ok(Some(Remotes::read(root)?.tracking(root, &branch)?))
}
fn branches(root: &Path) -> Result<Vec<LocalBranch>> {
    let bytes = stdout(git(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)%00%(committerdate:unix)%00%(worktreepath)%00",
            "refs/heads/",
        ],
    )?)?;
    let mut branches = vec![];
    for record in bytes
        .split(|b| *b == 0)
        .collect::<Vec<_>>()
        .as_chunks::<3>()
        .0
    {
        let name = record[0].strip_prefix(b"\n").unwrap_or(record[0]);
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        let folder = browser::raw_path(record[2]);
        let worktree = (!record[2].is_empty())
            .then(|| folder.canonicalize().unwrap_or(folder))
            .filter(|p| p != root);
        let committed_ms = std::str::from_utf8(record[1])
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .and_then(|t| t.checked_mul(1000));
        branches.push(LocalBranch {
            name: name.into(),
            committed_ms,
            worktree,
        });
    }
    Ok(branches)
}
fn base_ref(root: &Path, remote: Option<&str>) -> Result<Option<(String, String)>> {
    let mut candidates = vec![];
    if let Some(remote) = remote {
        let prefix = format!("refs/remotes/{remote}/");
        let symbolic = git(root, &["symbolic-ref", "-q", &format!("{prefix}HEAD")])?;
        if symbolic.status.success() {
            let target = String::from_utf8(stdout(symbolic)?)?;
            if let Some(name) = target.strip_prefix(&prefix) {
                candidates.push((target.clone(), name.to_owned()));
            }
        }
        candidates.extend(["main", "master"].map(|n| (format!("{prefix}{n}"), n.into())));
    }
    candidates.extend(["main", "master"].map(|n| (format!("refs/heads/{n}"), n.into())));
    for (reference, name) in candidates {
        if git(root, &["show-ref", "--verify", "--quiet", &reference])?
            .status
            .success()
        {
            return Ok(Some((reference, name)));
        }
    }
    Ok(None)
}
fn recent_commits(root: &Path, range: &str, upstream: Option<&Tracking>) -> Result<Vec<Commit>> {
    let bytes = stdout(git(
        root,
        &[
            "log",
            "--no-show-signature",
            "--encoding=UTF-8",
            "-n",
            "20",
            "-z",
            "--format=%H%x00%at%x00%s",
            range,
            "--",
        ],
    )?)?;
    let mut commits = Vec::new();
    for fields in bytes
        .split(|b| *b == 0)
        .collect::<Vec<_>>()
        .as_chunks::<3>()
        .0
    {
        commits.push(Commit {
            oid: std::str::from_utf8(fields[0])?.to_owned(),
            authored_ms: std::str::from_utf8(fields[1])?
                .parse::<u64>()?
                .saturating_mul(1000),
            subject: String::from_utf8_lossy(fields[2]).into_owned(),
            pushed: false,
        });
    }
    if let Some(tracked) = upstream.filter(|_| !commits.is_empty())
        && let (Some(reference), Some(ahead)) = (&tracked.upstream_ref, tracked.ahead)
    {
        if ahead == 0 {
            for commit in &mut commits {
                commit.pushed = true;
            }
        } else {
            // Restrict name-rev to the tracked ref. Git can name precisely its
            // ancestors, even if other local or remote branches contain a commit.
            let from = format!("--refs={reference}");
            let mut args = vec!["name-rev", "--name-only", &from];
            args.extend(commits.iter().map(|c| c.oid.as_str()));
            let names = line(root, &args)?;
            for (commit, name) in commits.iter_mut().zip(names.lines()) {
                commit.pushed = name != "undefined";
            }
        }
    }
    Ok(commits)
}
/// Keep only a public web origin and the two repository path components. A clone URL
/// may include SSH credentials, a port or HTTP user information.
fn github_repository(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let url;
    let (host, path) = if remote.contains("://") {
        url = url::Url::parse(remote).ok()?;
        (url.host_str()?, url.path())
    } else {
        let (authority, path) = remote.split_once(':')?;
        (authority.rsplit('@').next()?, path)
    };
    if !["github.com", "www.github.com", "ssh.github.com"]
        .iter()
        .any(|h| host.eq_ignore_ascii_case(h))
    {
        return None;
    }
    let (owner, repo) = path.trim_matches('/').split_once('/')?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    if ![owner, repo].iter().all(|s| {
        !s.is_empty()
            && *s != "."
            && *s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) {
        return None;
    }
    Some(format!("https://github.com/{owner}/{repo}"))
}

pub(super) fn github_remote(root: &Path, remote: Option<&str>) -> Option<String> {
    let url = line(root, &["remote", "get-url", "--", remote?]).ok()?;
    github_repository(&url)
}

pub(super) fn github_push_remote(root: &Path, remote: &str) -> Option<String> {
    let url = line(
        root,
        &["remote", "get-url", "--push", "--all", "--", remote],
    )
    .ok()?;
    // A single PR can only have one push destination.
    if url.contains('\n') {
        return None;
    }
    github_repository(&url)
}

/// Resolve references in project prose using the same local Git configuration as the branch panel.
pub fn project_github_repository(project: &Path) -> Option<String> {
    let branch = current_branch(project).ok()?;
    let config = Remotes::read(project).ok()?;
    github_remote(project, config.preferred(branch.as_deref()))
}

pub fn status(cwd: &Path) -> Result<Option<Status>> {
    let Some(tree) = inspect(cwd)? else {
        return Ok(None);
    };
    let root = &tree.root;
    let config = Remotes::read(root)?;
    let remote = config.preferred(tree.branch.as_deref()).map(str::to_owned);
    let github_repository = github_remote(root, remote.as_deref());
    let tracking = tree
        .branch
        .as_deref()
        .map(|b| config.tracking(root, b))
        .transpose()?;
    let push_github_repository = tracking
        .as_ref()
        .and_then(|tracking| github_push_remote(root, &tracking.push_target.as_ref()?.remote));
    let needs_push = push_github_repository.is_some()
        && tracking.as_ref().is_some_and(|tracking| {
            tracking
                .push_target
                .as_ref()
                .is_some_and(|target| needs_push(root, tracking, target))
        });
    let base = base_ref(root, remote.as_deref())?;
    let unborn = tree.oid.is_none();
    let commits = if unborn {
        vec![]
    } else {
        let upstream = tracking.as_ref().filter(|t| t.ahead.is_some());
        if let Some((reference, _)) = base
            .as_ref()
            .filter(|(_, b)| Some(b) != tree.branch.as_ref())
        {
            let published_to = upstream.filter(|t| {
                remote.is_some() && config.branch_remote(&t.branch) == remote.as_deref()
            });
            recent_commits(root, &format!("{reference}..HEAD"), published_to)?
        } else {
            let range = if upstream.is_some() {
                "@{upstream}..HEAD"
            } else {
                "HEAD"
            };
            recent_commits(root, range, None)?
        }
    };
    let fetch_path = browser::raw_path(&stdout(git(
        root,
        &["rev-parse", "--git-path", "FETCH_HEAD"],
    )?)?);
    let last_fetched_ms = std::fs::metadata(root.join(fetch_path))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok());
    let branches = branches(root)?;
    let changes = browser::changes(root)?.context("Git 工作树已改变")?;
    ensure!(
        changes.revision.branch() == tree.branch.as_deref()
            && changes.revision.oid() == tree.oid.as_deref(),
        "读取期间分支已改变，请刷新状态"
    );
    Ok(Some(Status {
        branches,
        changes,
        default_branch: base.map(|(_, name)| name),
        commits,
        github_repository,
        push_github_repository,
        needs_push,
        remote,
        tracking,
        last_fetched_ms,
        unborn,
        tree,
    }))
}

pub fn valid_branch_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "HEAD" | "@")
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|c| c <= 32 || c == 127 || b"~^:?*[\\".contains(&c))
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with(".lock"))
}
pub fn checkout(
    root: &Path,
    branch: &str,
    create: bool,
    revision: &super::actions::Revision,
) -> Result<()> {
    let _write = begin_write(root)?;
    ensure!(
        super::actions::Revision::read(root)? == *revision,
        "当前分支已更改，请重新选择"
    );
    if !create {
        return super::switch_local(root, branch);
    }
    ensure!(valid_branch_name(branch), "分支名称无效");
    stdout(git(root, &["check-ref-format", "--branch", branch])?)?;
    stdout(git(
        root,
        &["switch", "--no-overwrite-ignore", "--create", branch],
    )?)?;
    Ok(())
}
pub fn fetch(root: &Path, expected_remote: &str) -> Result<()> {
    let _write = begin_write(root)?;
    let remotes = Remotes::read(root)?;
    ensure!(
        !expected_remote.starts_with('-') && remotes.names.iter().any(|s| s == expected_remote),
        "远端已变更"
    );
    remote_command(root, &["fetch", "--prune", "--", expected_remote])
}
pub fn pull(root: &Path, branch: &str, upstream: &str) -> Result<()> {
    let _write = begin_write(root)?;
    let active = tracking(root)?.context("当前为分离 HEAD")?;
    ensure!(
        active.branch == branch && active.upstream.as_deref() == Some(upstream),
        "分支或上游已变更"
    );
    remote_command(
        root,
        &["pull", "--ff-only", "--no-rebase", "--no-autostash"],
    )
}
pub fn push(root: &Path, expected_branch: &str) -> Result<()> {
    let active = tracking(root)?.context("当前为分离 HEAD")?;
    let target = active.push_target.context("没有推送目标")?;
    ensure!(!target.publish, "请先发布分支");
    push_to(root, expected_branch, &target)
}
pub fn push_to(root: &Path, branch: &str, expected: &PushTarget) -> Result<()> {
    let _write = begin_write(root)?;
    push_current(root, branch, expected)
}

pub(super) fn needs_push(root: &Path, tracking: &Tracking, target: &PushTarget) -> bool {
    if target.publish {
        return true;
    }
    let upstream = format!("{}/{}", target.remote, target.branch);
    if tracking.upstream.as_deref() == Some(&upstream) {
        return tracking.ahead != Some(0);
    }
    let destination = format!("refs/remotes/{upstream}");
    !git(root, &["merge-base", "--is-ancestor", "HEAD", &destination])
        .is_ok_and(|output| output.status.success())
}

pub(super) fn push_current(root: &Path, branch: &str, expected: &PushTarget) -> Result<()> {
    let active = tracking(root)?.context("当前为分离 HEAD")?;
    ensure!(
        active.branch == branch && active.push_target.as_ref() == Some(expected),
        "推送目标已更改，请刷新"
    );
    let spec = format!("refs/heads/{branch}:refs/heads/{}", expected.branch);
    let mut args = vec!["push", "--porcelain"];
    if expected.publish {
        args.push("--set-upstream");
    }
    args.extend(["--", &expected.remote, &spec]);
    remote_command(root, &args)
}

fn remote_command(root: &Path, args: &[&str]) -> Result<()> {
    run_remote(
        super::git_command(root, args),
        std::time::Duration::from_secs(60),
    )
}

fn run_remote(mut command: std::process::Command, limit: std::time::Duration) -> Result<()> {
    use std::{
        io::{Read, Seek, SeekFrom},
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut diagnostics = tempfile::tempfile()?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(diagnostics.try_clone()?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let length = diagnostics.metadata()?.len();
            diagnostics.seek(SeekFrom::Start(length.saturating_sub(8192)))?;
            let mut tail = Vec::new();
            diagnostics.take(8192).read_to_end(&mut tail)?;
            let message = String::from_utf8_lossy(&tail);
            anyhow::bail!("Git {status} {}", message.trim());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // SSH and credential helpers can outlive git. The unreaped child
            // is the leader of the process group we created above.
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Git 同步超时，请获取远端状态后确认结果");
        }
        std::thread::sleep(remaining.min(Duration::from_millis(30)));
    }
}

#[derive(Debug, Clone)]
pub struct CommittedFile {
    pub line_counts: Option<(u64, u64)>,
    pub path: PathBuf,
    pub previous: Option<PathBuf>,
    pub status: char,
}
#[derive(Debug)]
pub struct CommitDetails {
    pub author: String,
    /// Complete original message, including the subject, for copying.
    pub body: String,
    /// Git's body paragraph(s) after the subject, for the inline card.
    pub description: String,
    pub files: Vec<CommittedFile>,
}
fn check_oid(oid: &str) -> Result<()> {
    ensure!(
        matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()),
        "提交标识无效"
    );
    Ok(())
}
pub fn commit_details(root: &Path, oid: &str) -> Result<CommitDetails> {
    check_oid(oid)?;
    let meta = line(
        root,
        &[
            "show",
            "--no-show-signature",
            "--no-patch",
            "--format=%an%x00%B%x00%b",
            oid,
            "--",
        ],
    )?;
    let (author, message) = meta.split_once('\0').context("无法读取提交信息")?;
    let (body, description) = message.split_once('\0').context("缺少提交正文")?;
    let show = |format| {
        stdout(git(
            root,
            &[
                "show",
                "--format=",
                "--no-ext-diff",
                "--no-textconv",
                "--diff-merges=first-parent",
                format,
                "--find-renames",
                "-z",
                oid,
                "--",
            ],
        )?)
    };
    let bytes = show("--name-status")?;
    let mut counts = browser::numstat(&show("--numstat")?);
    let mut fields = bytes.split(|b| *b == 0);
    let mut files = Vec::new();
    while let Some(status) = fields.next().and_then(|s| s.first()).copied() {
        let path = browser::raw_path(fields.next().context("缺少提交文件路径")?);
        let (previous, path) = if matches!(status, b'R' | b'C') {
            (
                Some(path),
                browser::raw_path(fields.next().context("缺少新路径")?),
            )
        } else {
            (None, path)
        };
        files.push(CommittedFile {
            line_counts: counts.remove(&path),
            path,
            previous,
            status: status as char,
        });
    }
    Ok(CommitDetails {
        author: author.into(),
        body: body.trim_end().into(),
        description: description.trim_end().into(),
        files,
    })
}
pub fn commit_patch(root: &Path, oid: &str, file: &CommittedFile) -> Result<browser::Preview> {
    check_oid(oid)?;
    let mut command = std::process::Command::new("git");
    command.current_dir(root).env("LC_ALL", "C").args([
        "--no-pager",
        "--literal-pathspecs",
        "show",
        "--no-show-signature",
        "--format=",
        "--diff-merges=first-parent",
        "--find-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        oid,
        "--",
    ]);
    if let Some(previous) = &file.previous {
        command.arg(previous);
    }
    command.arg(&file.path);
    browser::patch_preview(&mut command)
}

#[cfg(test)]
mod tests;
