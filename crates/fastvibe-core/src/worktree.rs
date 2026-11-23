//! Local Git worktrees used by the composer's branch picker.
pub mod actions;
pub mod browser;
pub mod draft;
pub(crate) mod events;
pub mod github;
pub mod mentions;
pub(crate) mod prepare;
pub mod settings;
pub mod sync;
pub mod watch;
pub use sync::current_branch;

use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[derive(Clone, Debug)]
pub struct Worktree {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub local_branches: Vec<String>,
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub conflicts: usize,
    pub operation: Option<&'static str>,
    pub operation_step: Option<(u32, u32)>,
    pub linked: bool,
}

fn git_command(directory: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args);
    command
}
fn git(directory: &Path, args: &[&str]) -> Result<Output> {
    git_command(directory, args)
        .output()
        .with_context(|| format!("无法在 {} 运行 Git", directory.display()))
}

fn stdout(output: Output) -> Result<Vec<u8>> {
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output
        .stdout
        .strip_suffix(b"\n")
        .unwrap_or(&output.stdout)
        .to_vec())
}

pub fn repository_root(directory: &Path) -> Result<Option<PathBuf>> {
    let root = git(directory, &["rev-parse", "--show-toplevel"])?;
    if !root.status.success()
        && String::from_utf8_lossy(&root.stderr).contains("not a git repository")
    {
        return Ok(None);
    }
    Ok(Some(browser::raw_path(&stdout(root)?)))
}

pub fn git_directory(directory: &Path) -> Result<PathBuf> {
    Ok(browser::raw_path(&stdout(git(
        directory,
        &["rev-parse", "--absolute-git-dir"],
    )?)?))
}

pub fn inspect(directory: &Path) -> Result<Option<Worktree>> {
    let Some(root) = repository_root(directory)? else {
        return Ok(None);
    };
    let bytes = stdout(git(
        &root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=no",
        ],
    )?)?;
    let mut records = bytes.split(|b| *b == 0).peekable();
    let mut branch = None;
    let mut oid = None;
    let mut upstream = None;
    let (mut ahead, mut behind) = (0, 0);
    while let Some(field) = records.next_if(|b| b.starts_with(b"# ")) {
        if let Some(name) = field.strip_prefix(b"# branch.head ")
            && name != b"(detached)"
        {
            branch = Some(std::str::from_utf8(name)?.to_owned());
        } else if let Some(id) = field.strip_prefix(b"# branch.oid ")
            && id != b"(initial)"
        {
            oid = Some(std::str::from_utf8(id)?.to_owned());
        } else if let Some(name) = field.strip_prefix(b"# branch.upstream ") {
            upstream = Some(std::str::from_utf8(name)?.to_owned());
        } else if let Some(counts) = field.strip_prefix(b"# branch.ab +") {
            let (a, b) = std::str::from_utf8(counts)?
                .split_once(" -")
                .context("无法读取上游计数")?;
            ahead = a.parse()?;
            behind = b.parse()?;
        }
    }
    let mut conflicts = 0;
    while let Some(entry) = records.next() {
        if entry.starts_with(b"u ") {
            conflicts += 1;
        }
        if entry.starts_with(b"2 ") {
            records.next();
        }
    }
    let head = branch.clone().unwrap_or_else(|| {
        format!(
            "HEAD @ {}",
            oid.as_deref()
                .and_then(|oid| oid.get(..7))
                .unwrap_or("HEAD")
        )
    });
    let directory = git_directory(&root)?;
    let refs = stdout(git(
        &root,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=2)",
            "refs/heads/",
        ],
    )?)?;
    // Skip names that cannot be represented in the picker, never round-trip them lossily to Git.
    let local_branches = refs
        .split(|b| *b == b'\n')
        .filter(|name| !name.is_empty())
        .filter_map(|name| std::str::from_utf8(name).ok().map(str::to_owned))
        .collect();
    Ok(Some(Worktree {
        root,
        branch,
        head,
        local_branches,
        oid,
        upstream,
        ahead,
        behind,
        conflicts,
        operation: operation_in(&directory),
        operation_step: rebase_step(&directory),
        linked: directory.join("commondir").is_file(),
        git_dir: directory,
    }))
}

pub(super) fn operation_in(dir: &Path) -> Option<&'static str> {
    [
        ("rebase-merge", "变基"),
        ("rebase-apply/applying", "应用补丁"),
        ("rebase-apply", "变基"),
        ("MERGE_HEAD", "合并"),
        ("CHERRY_PICK_HEAD", "遴选"),
        ("REVERT_HEAD", "还原"),
        ("sequencer", "执行序列"),
        ("BISECT_START", "二分查找"),
    ]
    .into_iter()
    .find(|(marker, _)| dir.join(marker).exists())
    .map(|(_, name)| name)
}

fn rebase_step(dir: &Path) -> Option<(u32, u32)> {
    let read = |path| {
        std::fs::read_to_string(dir.join(path))
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
    };
    let (step, total) = if dir.join("rebase-merge").is_dir() {
        (read("rebase-merge/msgnum")?, read("rebase-merge/end")?)
    } else if dir.join("rebase-apply").is_dir() && !dir.join("rebase-apply/applying").exists() {
        (read("rebase-apply/next")?, read("rebase-apply/last")?)
    } else {
        return None;
    };
    (step > 0 && step <= total).then_some((step, total))
}

pub fn switch_branch(root: &Path, branch: &str) -> Result<()> {
    let _write = actions::begin_write(root)?;
    switch_local(root, branch)
}
fn switch_local(root: &Path, branch: &str) -> Result<()> {
    // A stale picker must never DWIM a remote branch or resolve a revision expression.
    let reference = format!("refs/heads/{branch}");
    if !git(root, &["show-ref", "--verify", "--quiet", &reference])?
        .status
        .success()
    {
        bail!("本地分支已不存在：{branch}");
    }
    stdout(git(
        root,
        &[
            "switch",
            "--no-guess",
            "--no-overwrite-ignore",
            "--",
            branch,
        ],
    )?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_follow_the_worktree_and_switch_without_overwriting_edits() {
        let dir = std::env::temp_dir().join(format!("fastvibe-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(inspect(&dir).unwrap().is_none());
        assert!(current_branch(&dir).is_err());
        let run = |args: &[&str]| stdout(git(&dir, args).unwrap()).unwrap();
        run(&["init", "-b", "main"]);
        let empty = inspect(&dir).unwrap().unwrap();
        assert_eq!(empty.head, "main");
        assert_eq!(current_branch(&dir).unwrap().as_deref(), Some("main"));
        assert!(empty.local_branches.is_empty());

        let commit = || {
            run(&[
                "-c",
                "user.name=FastVibe",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "fixture",
            ])
        };
        let file = dir.join("notes");
        std::fs::write(&file, "main").unwrap();
        run(&["add", "notes"]);
        commit();
        run(&["switch", "-c", "feature/update"]);
        std::fs::write(&file, "feature").unwrap();
        run(&["add", "notes"]);
        commit();

        let nested = dir.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let tree = inspect(&nested).unwrap().unwrap();
        assert_eq!(tree.root, dir.canonicalize().unwrap());
        assert_eq!(tree.local_branches, ["feature/update", "main"]);
        switch_branch(&tree.root, "main").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "main");

        std::fs::write(&file, "unsaved").unwrap();
        assert!(switch_branch(&tree.root, "feature/update").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "unsaved");
        assert_eq!(inspect(&nested).unwrap().unwrap().head, "main");
        assert!(switch_branch(&dir, "missing").is_err());

        let linked = dir.join("linked");
        run(&["worktree", "add", "linked", "feature/update"]);
        assert_eq!(inspect(&linked).unwrap().unwrap().head, "feature/update");
        run(&["-C", "linked", "switch", "--detach"]);
        let detached = inspect(&linked).unwrap().unwrap();
        assert!(detached.branch.is_none());
        assert_eq!(current_branch(&linked).unwrap(), None);
        run(&["tag", "main"]);
        assert_eq!(current_branch(&nested).unwrap().as_deref(), Some("main"));
        assert!(detached.head.starts_with("HEAD @ "));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
