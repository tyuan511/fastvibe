use super::*;
use crate::worktree::{actions::begin_write, git_directory, operation_in};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

#[derive(Debug, PartialEq, Eq)]
pub struct Removal {
    checkout: Checkout,
    head: String,
    changes: usize,
    fingerprint: u64,
    unpushed: usize,
    merged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalReason {
    Manual,
    Archived,
    Deleting,
}

pub enum RemovalOutcome {
    FolderRemoved,
    FolderAndBranchRemoved,
    BranchKept(String),
}

impl Removal {
    /// Roll back a freshly created checkout only while its branch and files are untouched.
    pub(crate) fn discard_created(
        tree: &Checkout,
        unused: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let review = Self::inspect(tree)?.context("找不到刚创建的工作树")?;
        ensure!(
            review.changes == 0 && review.head == tree.oid,
            "新工作树已有改动"
        );
        match review.remove(true, unused)? {
            RemovalOutcome::FolderAndBranchRemoved => Ok(()),
            RemovalOutcome::BranchKept(error) => bail!("{error}"),
            RemovalOutcome::FolderRemoved => bail!("新分支仍然存在"),
        }
    }

    pub fn checkout(&self) -> &Checkout {
        &self.checkout
    }

    pub fn changes(&self) -> usize {
        self.changes
    }

    pub fn unpushed(&self) -> usize {
        self.unpushed
    }

    pub fn can_delete_branch(&self) -> bool {
        self.changes == 0 && self.merged
    }

    pub(crate) fn inspect(tree: &Checkout) -> Result<Option<Self>> {
        if !tree.path.try_exists()? {
            return Ok(None);
        }
        ensure!(tree.path != tree.source, "不能移除项目的工作目录");
        tree.verify_existing(Some(&tree.branch))?;
        let entries = registrations(&tree.source)?;
        ensure!(
            entries
                .iter()
                .skip(1)
                .any(|entry| entry.path == tree.path && !entry.locked),
            "此工作树已被锁定或属于主工作目录"
        );
        ensure!(
            operation_in(&git_directory(&tree.path)?).is_none(),
            "请先完成工作树中正在进行的 Git 操作"
        );
        let head = commit(&tree.source, &format!("refs/heads/{}", tree.branch))?
            .context("工作树分支已不存在")?;
        let mut targets = Vec::new();
        for reference in [
            tree.base.clone(),
            format!("{}@{{upstream}}", tree.base),
            "refs/remotes/origin/HEAD".to_owned(),
        ] {
            if let Some(target) = commit(&tree.source, &reference)?
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
        let mut args = vec![
            "rev-list",
            "--count",
            &head,
            "--not",
            "--remotes",
            &tree.oid,
        ];
        args.extend(targets.iter().map(String::as_str));
        let unpushed = std::str::from_utf8(&stdout(git(&tree.source, &args)?)?)?.parse()?;
        let (changes, fingerprint) = changed_files(&tree.path)?;
        let mut merged = false;
        if changes == 0 {
            merged = is_ancestor(&tree.source, &head, &tree.oid)?;
            for target in targets {
                if merged || merged_into(&tree.source, &head, &target)? {
                    merged = true;
                    break;
                }
            }
        }
        Ok(Some(Self {
            checkout: tree.clone(),
            head,
            changes,
            fingerprint,
            unpushed,
            merged,
        }))
    }

    pub(crate) fn remove(
        &self,
        delete_branch: bool,
        check_session: impl FnOnce() -> Result<()>,
    ) -> Result<RemovalOutcome> {
        let tree = &self.checkout;
        ensure!(tree.path != tree.source, "不能移除项目的工作目录");
        let _source = begin_write(&tree.source)?;
        tree.verify_existing(Some(&tree.branch))?;
        let _target = begin_write(&tree.path)?;
        ensure!(
            Self::inspect(tree)?.as_ref() == Some(self),
            "工作树在确认期间发生了变化，请重新检查"
        );
        ensure!(
            !delete_branch || self.can_delete_branch(),
            "分支还有未合并的改动"
        );
        check_session()?;
        let mut command = git_command(&tree.source, &["worktree", "remove"]);
        if self.changes > 0 {
            command.arg("--force");
        }
        stdout(command.arg("--").arg(&tree.path).output()?).context("移除工作树失败")?;
        if !delete_branch {
            return Ok(RemovalOutcome::FolderRemoved);
        }
        Ok(match self.delete_branch() {
            Ok(()) => RemovalOutcome::FolderAndBranchRemoved,
            Err(error) => RemovalOutcome::BranchKept(format!("{error:#}")),
        })
    }

    fn delete_branch(&self) -> Result<()> {
        let tree = &self.checkout;
        ensure!(
            !registrations(&tree.source)?
                .iter()
                .any(|entry| entry.branch.as_deref() == Some(&tree.branch)),
            "分支已在其他工作树中使用"
        );
        // Match the reviewed commit even if another Git client updated the branch meanwhile.
        stdout(git(
            &tree.source,
            &[
                "update-ref",
                "-d",
                &format!("refs/heads/{}", tree.branch),
                &self.head,
            ],
        )?)?;
        Ok(())
    }
}

fn commit(root: &Path, reference: &str) -> Result<Option<String>> {
    let resolved = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    if resolved.status.code() == Some(1) {
        return Ok(None);
    }
    Ok(Some(String::from_utf8(stdout(resolved)?)?))
}

fn is_ancestor(root: &Path, head: &str, target: &str) -> Result<bool> {
    let ancestry = git(root, &["merge-base", "--is-ancestor", head, target])?;
    match ancestry.status.code() {
        Some(1) => Ok(false),
        _ => stdout(ancestry).map(|_| true),
    }
}

fn merged_into(root: &Path, head: &str, target: &str) -> Result<bool> {
    if is_ancestor(root, head, target)? {
        return Ok(true);
    }
    let merged = git(root, &["merge-tree", "--write-tree", target, head])?;
    if !merged.status.success() {
        return Ok(false);
    }
    let tree = stdout(git(root, &["rev-parse", &format!("{target}^{{tree}}")])?)?;
    Ok(merged.stdout.split(|byte| *byte == b'\n').next() == Some(tree.as_slice()))
}

fn changed_files(root: &Path) -> Result<(usize, u64)> {
    let status = stdout(git(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--renames",
            "--untracked-files=all",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ],
    )?)?;
    if status.is_empty() {
        return Ok((0, 0));
    }
    let mut fingerprint = DefaultHasher::new();
    status.hash(&mut fingerprint);
    stdout(git(root, &["ls-files", "--stage", "-z"])?)?.hash(&mut fingerprint);
    let mut count = 0;
    let mut entries = status
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        count += 1;
        let path = root.join(raw_path(entry.get(3..).context("无法读取工作树状态")?));
        if entry[..2].iter().any(|flag| matches!(flag, b'R' | b'C')) {
            entries.next();
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                metadata.len().hash(&mut fingerprint);
                metadata.modified()?.hash(&mut fingerprint);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    (metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
                        .hash(&mut fingerprint);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok((count, fingerprint.finish()))
}
