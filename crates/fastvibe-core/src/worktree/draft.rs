//! The new-chat route selects a base without changing the project's checked-out branch.
mod removal;
pub use removal::{Removal, RemovalOutcome, RemovalReason};

use super::{browser::raw_path, git, git_command, repository_root, settings::Settings, stdout};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub enabled: bool,
    /// A full local or remote ref. None follows HEAD at send time.
    pub base: Option<String>,
}

impl Choice {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub source: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    pub oid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Present,
    Missing,
    BranchGone,
}

#[derive(Clone, Debug)]
pub struct Base {
    pub reference: String,
    pub remote: bool,
    pub committed_ms: Option<u64>,
    pub oid: String,
}

pub fn short_ref(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or(reference)
}

pub fn bases(root: &Path) -> Result<Vec<Base>> {
    let refs = stdout(git(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(symref)%09%(committerdate:unix)%09%(objectname)",
            "refs/heads/",
            "refs/remotes/",
        ],
    )?)?;
    Ok(refs
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut fields = std::str::from_utf8(line).ok()?.split('\t');
            let reference = fields.next()?;
            let symbolic = fields.next()?;
            let committed_ms = fields
                .next()?
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(1000));
            let oid = fields.next()?.to_owned();
            symbolic.is_empty().then(|| Base {
                remote: reference.starts_with("refs/remotes/"),
                reference: reference.into(),
                committed_ms,
                oid,
            })
        })
        .collect())
}

fn prompt_slug(prompt: &str, id: Uuid) -> String {
    let mut slug = String::new();
    for word in prompt.split_whitespace() {
        let word = word
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| char::from(b.to_ascii_lowercase()))
            .collect::<String>();
        if word.is_empty() {
            continue;
        }
        if slug.is_empty() {
            slug.push_str(&word[..word.len().min(40)]);
        } else if slug.len() + 1 + word.len() <= 40 {
            slug.push('-');
            slug.push_str(&word);
        } else {
            break;
        }
    }
    if slug.is_empty() {
        format!("session-{}", &id.simple().to_string()[..6])
    } else {
        slug
    }
}

fn writable_root(path: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(path)?;
    tempfile::tempfile_in(path)?;
    path.canonicalize()
}

pub(crate) fn plan(
    project: &Path,
    fallback: &Path,
    choice: &Choice,
    settings: &Settings,
    slug: &str,
    prompt: &str,
    id: Uuid,
) -> Result<Checkout> {
    let source = repository_root(project)?
        .context("项目文件夹不是 Git 工作树")?
        .canonicalize()?;
    let base = choice.base.as_deref().unwrap_or("HEAD");
    let oid = String::from_utf8(
        stdout(git(
            &source,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        )?)
        .context("基础分支没有可用的提交")?,
    )?;
    let base = if base == "HEAD" {
        super::current_branch(&source)?.unwrap_or_else(|| oid.clone())
    } else {
        short_ref(base).to_string()
    };
    let desired = if slug.is_empty() {
        settings.automatic_branch(&prompt_slug(prompt, id))?
    } else {
        settings.named_branch(slug)?
    };
    let name = source
        .file_name()
        .context("无法确定工作树目录")?
        .to_string_lossy();
    let beside = source.with_file_name(format!("{name}-worktrees"));
    let root = match writable_root(&beside) {
        Ok(p) => p,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            writable_root(fallback)?
        }
        Err(e) => return Err(e.into()),
    };
    let fold = |name: &str| {
        if cfg!(any(target_os = "macos", windows)) {
            name.to_lowercase()
        } else {
            name.to_owned()
        }
    };
    let refs = bases(&source)?
        .into_iter()
        .map(|r| (r.remote, fold(short_ref(&r.reference))))
        .collect::<Vec<_>>();
    for n in 1..=100 {
        let branch = if n == 1 {
            desired.clone()
        } else {
            format!("{desired}-{n}")
        };
        ensure!(branch.encode_utf16().count() <= 100, "分支名过长");
        let key = fold(&branch);
        if refs
            .iter()
            .any(|(remote, r)| *r == key || (*remote && r.ends_with(&format!("/{key}"))))
        {
            continue;
        }
        let prefix: String = branch
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .take(24)
            .collect();
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let path = root.join(format!(
            "{prefix}-{}{suffix}",
            &id.simple().to_string()[..8]
        ));
        if path.try_exists()? {
            continue;
        }
        return Ok(Checkout {
            source,
            path,
            branch,
            base,
            oid,
        });
    }
    bail!("无法找到可用的工作树和分支名")
}

struct Registered {
    path: PathBuf,
    branch: Option<String>,
    locked: bool,
}

fn registrations(root: &Path) -> Result<Vec<Registered>> {
    let raw = stdout(git(root, &["worktree", "list", "--porcelain", "-z"])?)?;
    let mut items: Vec<Registered> = Vec::new();
    for field in raw.split(|&b| b == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            items.push(Registered {
                path: raw_path(path),
                branch: None,
                locked: false,
            });
        } else if let Some(entry) = items.last_mut() {
            if let Some(branch) = field.strip_prefix(b"branch refs/heads/") {
                entry.branch = std::str::from_utf8(branch).ok().map(str::to_owned);
            } else if field == b"locked" || field.starts_with(b"locked ") {
                entry.locked = true;
            }
        }
    }
    Ok(items)
}

impl Checkout {
    /// A session can recover its folder if the original branch still exists.
    pub fn availability(&self) -> Result<Availability> {
        match fs::metadata(&self.path) {
            Ok(metadata) => {
                ensure!(metadata.is_dir(), "工作树路径已被其他文件占用");
                return Ok(Availability::Present);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => (),
            Err(err) => return Err(err).context("无法访问会话工作树"),
        }
        let reference = format!("refs/heads/{}", self.branch);
        let result = git(
            &self.source,
            &["show-ref", "--verify", "--quiet", &reference],
        )?;
        match result.status.code() {
            Some(0) => Ok(Availability::Missing),
            Some(1) => Ok(Availability::BranchGone),
            _ => bail!(
                "无法检查工作树分支。{}",
                String::from_utf8_lossy(&result.stderr).trim()
            ),
        }
    }

    pub(crate) fn verify_existing(&self, required_branch: Option<&str>) -> Result<()> {
        ensure!(
            repository_root(&self.path)?.as_deref() == Some(self.path.as_path()),
            "工作树目录已被其他文件占用"
        );
        let common = |p: &Path| -> Result<PathBuf> {
            Ok(raw_path(&stdout(git(
                p,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )?)?)
            .canonicalize()?)
        };
        ensure!(
            common(&self.path)? == common(&self.source)?,
            "工作目录已属于其他仓库"
        );
        let entry = registrations(&self.source)?
            .into_iter()
            .find(|r| r.path == self.path)
            .context("此目录未注册为项目的工作树")?;
        if let Some(branch) = required_branch {
            ensure!(
                entry.branch.as_deref() == Some(branch),
                "此目录使用了其他工作树分支"
            );
        }
        Ok(())
    }

    /// A committed reservation can survive a crash on either side of `git worktree add`.
    /// Reuse only the recorded directory registered by this particular repository.
    pub(crate) fn materialize(&self, previously_ready: bool) -> Result<()> {
        if self.path.try_exists()? {
            return self.verify_existing((!previously_ready).then_some(self.branch.as_str()));
        }
        let entries = registrations(&self.source)?;
        let registered = entries.iter().find(|r| r.path == self.path);
        let recreate = previously_ready || registered.is_some();
        let mut cmd = git_command(&self.source, &["worktree", "add"]);
        if let Some(entry) = registered {
            ensure!(
                !entry.locked && entry.branch.as_deref() == Some(&self.branch),
                "原工作树被锁定或已更换分支"
            );
            ensure!(
                !entries
                    .iter()
                    .any(|r| r.path != self.path && r.branch.as_deref() == Some(&self.branch)),
                "分支已在其他工作树中使用"
            );
            cmd.arg("--force");
        }
        fs::create_dir_all(self.path.parent().context("工作树路径无效")?)?;
        if recreate {
            stdout(git(
                &self.source,
                &[
                    "show-ref",
                    "--verify",
                    &format!("refs/heads/{}", self.branch),
                ],
            )?)
            .context("工作树分支不存在")?;
            cmd.arg("--").arg(&self.path).arg(&self.branch);
        } else {
            cmd.arg("-b")
                .arg(&self.branch)
                .arg("--")
                .arg(&self.path)
                .arg(&self.oid);
        }
        stdout(cmd.output()?).context("创建工作树失败")?;
        Ok(())
    }
}
