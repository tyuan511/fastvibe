//! Path-scoped Git writes from the review panel.
use super::{
    browser::{self, Source},
    git, stdout,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Seek, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

/// Identity of the worktree, symbolic branch and commit shown at confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    git_dir: PathBuf,
    symbolic: Option<Vec<u8>>,
    oid: Option<String>,
}

impl Revision {
    pub(super) fn read(root: &Path) -> Result<Self> {
        let symbolic = git(root, &["symbolic-ref", "--quiet", "HEAD"])?;
        let symbolic = match symbolic.status.code() {
            Some(1) => None,
            _ => Some(stdout(symbolic)?),
        };
        let head = git(root, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
        let oid = match head.status.code() {
            Some(1) if symbolic.is_some() => None,
            _ => Some(String::from_utf8(stdout(head)?)?),
        };
        Ok(Self {
            git_dir: git_directory(root)?,
            symbolic,
            oid,
        })
    }
    pub fn branch(&self) -> Option<&str> {
        std::str::from_utf8(self.symbolic.as_ref()?.strip_prefix(b"refs/heads/")?).ok()
    }
    pub fn oid(&self) -> Option<&str> {
        self.oid.as_deref()
    }
    pub(super) fn git_dir(&self) -> &Path {
        &self.git_dir
    }
}

pub(crate) struct WriteGuard {
    _lock: File,
    git_dir: PathBuf,
}
pub(crate) fn git_directory(cwd: &Path) -> Result<PathBuf> {
    Ok(
        browser::raw_path(&stdout(git(cwd, &["rev-parse", "--absolute-git-dir"])?)?)
            .canonicalize()?,
    )
}
pub(crate) fn begin_write(cwd: &Path) -> Result<WriteGuard> {
    let git_dir = git_directory(cwd)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(git_dir.join("fastvibe-operation.lock"))?;
    lock.try_lock().context("此工作树有 Git 操作正在进行")?;
    Ok(WriteGuard {
        _lock: lock,
        git_dir,
    })
}

// Git's conventional lock blocks competing native index writers. Using the lock as
// an alternate index lets Git run its ordinary path-limited commit and hooks while
// staging newly selected names privately. A failed hook leaves the real index intact.
struct IndexWrite {
    index: PathBuf,
    lock: PathBuf,
    remove_on_drop: bool,
}
impl IndexWrite {
    fn begin(root: &Path) -> Result<Self> {
        let index = browser::raw_path(&stdout(git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )?)?);
        let mut lock = index.as_os_str().to_owned();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
            .context("无法锁定 Git 暂存区，请检查是否有其他 Git 操作正在进行")?;
        let write = Self {
            index,
            lock,
            remove_on_drop: true,
        };
        match File::open(&write.index) {
            Ok(mut source) => {
                std::io::copy(&mut source, &mut file)?;
                file.set_permissions(source.metadata()?.permissions())?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                drop(file);
                write.run(root, &["read-tree", "--empty"], None)?;
            }
            Err(e) => return Err(e.into()),
        }
        Ok(write)
    }
    fn run(&self, root: &Path, args: &[&str], paths: Option<&BTreeSet<PathBuf>>) -> Result<()> {
        let mut command = Command::new("git");
        command
            .current_dir(root)
            .env("LC_ALL", "C")
            .env("GIT_INDEX_FILE", &self.lock)
            .arg("--literal-pathspecs")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(paths) = paths {
            let mut input = tempfile::tempfile()?;
            for path in paths {
                input.write_all(path.as_os_str().as_encoded_bytes())?;
                input.write_all(&[0])?;
            }
            input.rewind()?;
            command
                .args(["--pathspec-from-file=-", "--pathspec-file-nul"])
                .stdin(input);
        }
        let result = command.output()?;
        ensure!(result.status.success(), "{}", {
            let error = String::from_utf8_lossy(&result.stderr);
            if error.trim().is_empty() {
                String::from_utf8_lossy(&result.stdout).trim().to_owned()
            } else {
                error.trim().to_owned()
            }
        });
        Ok(())
    }
    fn publish(&mut self) -> Result<()> {
        fs::rename(&self.lock, &self.index).context("无法更新 Git 暂存区")?;
        self.remove_on_drop = false;
        Ok(())
    }
}
impl Drop for IndexWrite {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

struct Selection {
    root: PathBuf,
    paths: BTreeSet<PathBuf>,
    untracked: BTreeSet<PathBuf>,
}
fn select(
    cwd: &Path,
    paths: &[PathBuf],
    expected: &Revision,
    guard: &WriteGuard,
) -> Result<Selection> {
    ensure!(
        !paths.is_empty() && paths.len() <= 1000,
        "请选择 1 至 1000 个变更文件"
    );
    ensure!(
        super::operation_in(&guard.git_dir).is_none(),
        "仓库正在执行其他 Git 操作"
    );
    let changes = browser::changes(cwd)?.context("工作目录不是 Git 仓库")?;
    ensure!(
        &changes.revision == expected,
        "分支或提交已改变，请刷新后重试"
    );
    ensure!(
        !changes.files.iter().any(|c| c.status == 'U'),
        "请先解决仓库中的冲突"
    );
    let mut selected = BTreeSet::new();
    let mut untracked = BTreeSet::new();
    for c in &changes.files {
        if c.status == 'R'
            && let Some(old) = &c.old_path
            && (paths.contains(old) || paths.contains(&c.path))
            && (changes.files.iter().any(|other| other.path == *old)
                || exists_with_spelling(&changes.root, old)?)
        {
            ensure!(
                paths.contains(old) == paths.contains(&c.path),
                "重命名的旧路径 {} 中有独立变更，请一并选择或先移开该文件",
                old.display()
            );
        }
    }
    for path in paths {
        ensure!(
            path.components()
                .all(|c| matches!(c,Component::Normal(n) if !n.eq_ignore_ascii_case(".git")))
                && !path.as_os_str().is_empty(),
            "无效的仓库文件路径"
        );
        let exact = changes.files.iter().any(|c| c.path == *path);
        let matches = changes.files.iter().filter(|c| {
            if exact {
                c.path == *path
            } else {
                c.status == 'R' && c.old_path.as_ref() == Some(path)
            }
        });
        let mut found = false;
        for c in matches {
            found = true;
            selected.insert(c.path.clone());
            if c.source == Source::Untracked {
                untracked.insert(c.path.clone());
            }
            if c.status == 'R'
                && let Some(old) = &c.old_path
            {
                selected.insert(old.clone());
            }
        }
        ensure!(found, "{} 已无待处理变更，请刷新后重试", path.display());
    }
    for p in &selected {
        validate_leaf(&changes.root, p)?;
    }
    // A removed submodule may no longer be a directory in the working tree.
    let names = selected.iter().collect::<Vec<_>>();
    let arg_bytes: usize = names.iter().map(|p| p.as_os_str().len() + 16).sum();
    let batch_size = if arg_bytes <= 64 * 1024 {
        names.len()
    } else {
        16
    };
    for args in [
        Some(vec!["ls-files", "--stage", "-z", "--"]),
        expected.oid().map(|oid| vec!["ls-tree", "-z", oid, "--"]),
    ]
    .into_iter()
    .flatten()
    {
        // These read-only subcommands have no NUL-delimited stdin pathspec
        // option. Bound argv on platforms with small argument-size limits.
        for batch in names.chunks(batch_size) {
            let output = Command::new("git")
                .current_dir(&changes.root)
                .env("LC_ALL", "C")
                .arg("--literal-pathspecs")
                .args(&args)
                .args(batch)
                .output()?;
            let bytes = stdout(output)?;
            ensure!(
                !bytes
                    .split(|&b| b == 0)
                    .any(|rec| rec.starts_with(b"160000 ")),
                "请在子仓库中处理其变更"
            );
        }
    }
    Ok(Selection {
        root: changes.root,
        paths: selected,
        untracked,
    })
}

// A rename can have an ignored, untracked file at its previous location. On
// case-insensitive volumes the same spelling check also permits case-only renames.
fn exists_with_spelling(root: &Path, path: &Path) -> Result<bool> {
    match fs::symlink_metadata(root.join(path)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let mut dir = root.to_path_buf();
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Ok(false);
        };
        let mut found = false;
        for entry in fs::read_dir(&dir)? {
            if entry?.file_name() == part {
                found = true;
                break;
            }
        }
        if !found {
            return Ok(false);
        }
        dir.push(part);
    }
    Ok(true)
}

fn validate_leaf(root: &Path, path: &Path) -> Result<()> {
    let mut full = root.to_path_buf();
    for part in path.components() {
        ensure!(
            matches!(part,Component::Normal(n) if !n.eq_ignore_ascii_case(".git")),
            "无效的文件路径"
        );
        full.push(part);
        match fs::symlink_metadata(&full) {
            Ok(metadata) if full == root.join(path) => ensure!(
                metadata.is_file() || metadata.is_symlink(),
                "不可处理目录或特殊文件：{}",
                path.display()
            ),
            Ok(metadata) => ensure!(
                metadata.is_dir() && !metadata.is_symlink(),
                "父目录已被替换：{}",
                full.display()
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Commit the current working versions of the selected repository-relative files.
/// Other entries already staged by the user remain available for a later commit.
pub fn commit_changes(
    cwd: &Path,
    paths: &[PathBuf],
    message: &str,
    expected: &Revision,
) -> Result<()> {
    ensure!(
        !message.trim().is_empty() && !message.contains('\0'),
        "请输入有效的提交信息"
    );
    let guard = begin_write(cwd)?;
    let mut index = IndexWrite::begin(cwd)?;
    let chosen = select(cwd, paths, expected, &guard)?;
    if !chosen.untracked.is_empty() {
        index.run(
            &chosen.root,
            &["add", "--intent-to-add"],
            Some(&chosen.untracked),
        )?;
    }
    ensure!(
        Revision::read(&chosen.root)? == *expected,
        "分支或提交已改变，请刷新后重试"
    );
    index.run(
        &chosen.root,
        &["commit", "--only", "-m", message],
        Some(&chosen.paths),
    )?;
    if let Err(e) = index.publish() {
        // HEAD has already advanced. Preserve the matching index for recovery.
        index.remove_on_drop = false;
        bail!(
            "提交已创建，暂存区更新失败；对应索引保存在 {}：{e:#}",
            index.lock.display()
        );
    }
    Ok(())
}

/// Restore selected paths in the working tree and index to the reviewed revision.
/// Call after confirmation: selected new files, including untracked ones, are removed.
pub fn discard_changes(cwd: &Path, paths: &[PathBuf], expected: &Revision) -> Result<()> {
    let guard = begin_write(cwd)?;
    let mut index = IndexWrite::begin(cwd)?;
    let chosen = select(cwd, paths, expected, &guard)?;
    if !chosen.untracked.is_empty() {
        index.run(
            &chosen.root,
            &["add", "--intent-to-add"],
            Some(&chosen.untracked),
        )?;
    }
    let target = match expected.oid() {
        Some(oid) => oid.to_owned(),
        None => String::from_utf8(stdout(git(
            &chosen.root,
            &["hash-object", "-t", "tree", "--stdin"],
        )?)?)?,
    };
    let backup = backup::Backup::capture(&chosen.root, &chosen.paths, &guard.git_dir)?;
    ensure!(
        Revision::read(&chosen.root)? == *expected,
        "分支或提交已改变，请刷新后重试"
    );
    let result = index
        .run(
            &chosen.root,
            &["restore", "--source", &target, "--staged", "--worktree"],
            Some(&chosen.paths),
        )
        .and_then(|()| index.publish());
    if let Err(e) = result {
        if let Err(recovery) = backup.restore(&chosen.root, &target) {
            let backup_dir = backup.keep();
            bail!(
                "{e:#}；工作区恢复失败，备份保存在 {}：{recovery:#}",
                backup_dir.display()
            );
        }
        return Err(e);
    }
    Ok(())
}

mod backup;
#[cfg(test)]
mod tests;
