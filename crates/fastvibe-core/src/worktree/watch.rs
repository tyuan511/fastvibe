//! Changes to the checked-out branch, its upstream, or the repository index.
use super::browser::raw_path;
use anyhow::Result;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    future::Future,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub struct MetadataWatch {
    _watcher: RecommendedWatcher,
    changes: async_channel::Receiver<()>,
}

/// Watch the nearest existing parent without watching files inside the checkout.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CheckoutFolder {
    parent: PathBuf,
    folder: PathBuf,
}

impl CheckoutFolder {
    pub fn new(folder: &Path) -> Option<Self> {
        for ancestor in folder.parent()?.ancestors() {
            let Ok(parent) = ancestor.canonicalize() else {
                continue;
            };
            if parent.is_dir() {
                let folder = parent.join(folder.strip_prefix(ancestor).ok()?);
                return Some(Self { parent, folder });
            }
        }
        None
    }
}

fn metadata_dirs(git_dir: &Path) -> Result<Vec<PathBuf>> {
    let private = git_dir.canonicalize()?;
    let common = match std::fs::read(private.join("commondir")) {
        Ok(bytes) => {
            let path = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
            #[cfg(windows)]
            let path = path.strip_suffix(b"\r").unwrap_or(path);
            private.join(raw_path(path)).canonicalize()?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![private]),
        Err(e) => return Err(e.into()),
    };
    Ok(if common == private {
        vec![private]
    } else {
        vec![private, common]
    })
}

fn relevant(event: &Event, dirs: &[PathBuf], checkout: Option<&CheckoutFolder>) -> bool {
    if event.need_rescan() {
        return true;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.is_empty()
        || event.paths.iter().any(|path| {
            if checkout.is_some_and(|checkout| checkout.folder.starts_with(path)) {
                return true;
            }
            let Some(relative) = dirs.iter().find_map(|dir| path.strip_prefix(dir).ok()) else {
                return false;
            };
            !(relative.starts_with("objects")
                || relative.starts_with("logs")
                || relative.extension().is_some_and(|ext| ext == "lock"))
        })
}

impl MetadataWatch {
    pub fn open(git_dir: &Path) -> Result<Self> {
        Self::open_target(Some(git_dir), None)
    }

    pub fn open_target(git_dir: Option<&Path>, checkout: Option<&CheckoutFolder>) -> Result<Self> {
        let dirs = git_dir.map(metadata_dirs).transpose()?.unwrap_or_default();
        // Some platforms have a limited watch budget. Retry with only the metadata
        // that affects the visible state when the entire private directory will not fit.
        Self::subscribe(&dirs, checkout, true).or_else(|_| Self::subscribe(&dirs, checkout, false))
    }

    fn subscribe(
        dirs: &[PathBuf],
        checkout: Option<&CheckoutFolder>,
        full_private: bool,
    ) -> Result<Self> {
        let roots = dirs.to_vec();
        let folder = checkout.cloned();
        let (tx, changes) = async_channel::bounded(1);
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<Event>| match result {
                Ok(event) if relevant(&event, &roots, folder.as_ref()) => {
                    let _ = tx.try_send(());
                }
                Err(_) => {
                    tx.close();
                }
                _ => {}
            })?;
        if let Some(checkout) = checkout
            && !dirs.contains(&checkout.parent)
        {
            watcher.watch(&checkout.parent, RecursiveMode::NonRecursive)?;
        }
        for (i, dir) in dirs.iter().enumerate() {
            if i == 0 && full_private {
                watcher.watch(dir, RecursiveMode::Recursive)?;
                continue;
            }
            watcher.watch(dir, RecursiveMode::NonRecursive)?;
            for name in ["refs", "reftable"] {
                let child = dir.join(name);
                if child.is_dir() {
                    watcher.watch(&child, RecursiveMode::Recursive)?;
                }
            }
        }
        Ok(Self {
            _watcher: watcher,
            changes,
        })
    }

    /// Coalesce until quiet, with a two-second upper bound during sustained Git writes.
    /// A closed stream asks the owner to reopen the operating-system watcher.
    pub async fn changed<F: Future<Output = ()>>(&self, timer: impl Fn(Duration) -> F) -> bool {
        if self.changes.recv().await.is_err() {
            return false;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            tokio::select! {
                biased;
                _ = timer(left.min(Duration::from_millis(300))) => return true,
                next = self.changes.recv() => if next.is_err() { return false; },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, ModifyKind, RenameMode};

    #[tokio::test]
    async fn checkout_folder_watch_observes_a_removal_and_recreation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("active");
        std::fs::create_dir(&folder)?;
        let target = CheckoutFolder::new(&folder).unwrap();
        let watch = MetadataWatch::open_target(None, Some(&target))?;
        std::fs::remove_dir(&folder)?;
        assert!(
            tokio::time::timeout(Duration::from_secs(8), watch.changed(tokio::time::sleep)).await?
        );
        std::fs::create_dir(&folder)?;
        assert!(
            tokio::time::timeout(Duration::from_secs(8), watch.changed(tokio::time::sleep)).await?
        );
        Ok(())
    }

    #[test]
    fn activity_in_objects_logs_and_lockfiles_does_not_refresh_the_composer() {
        let common = PathBuf::from("/git");
        let private = common.join("worktrees/topic");
        let dirs = [private.clone(), common.clone()];
        let write = |path| Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path);
        for path in [
            common.join("objects/ab/cd"),
            common.join("logs/refs/heads/main"),
            private.join("logs/HEAD"),
            private.join("index.lock"),
            PathBuf::from("/other/HEAD"),
        ] {
            assert!(!relevant(&write(path), &dirs, None));
        }
        assert!(relevant(
            &write(common.join("refs/remotes/origin/main")),
            &dirs,
            None
        ));
        assert!(relevant(
            &write(private.join("rebase-merge/msgnum")),
            &dirs,
            None
        ));
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(private.join("HEAD.lock"))
            .add_path(private.join("HEAD"));
        assert!(relevant(&rename, &dirs, None));
        assert!(!relevant(
            &Event::new(EventKind::Access(AccessKind::Read)).add_path(private.join("HEAD")),
            &dirs,
            None
        ));
    }

    #[tokio::test]
    async fn linked_worktree_observes_external_checkouts_and_shared_refs() -> Result<()> {
        use crate::worktree::{git, inspect, stdout};
        let temp = tempfile::tempdir()?;
        let main = temp.path().join("main");
        let linked = temp.path().join("linked");
        std::fs::create_dir(&main)?;
        stdout(git(&main, &["init", "-b", "main"])?)?;
        stdout(git(
            &main,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        )?)?;
        stdout(git(
            &main,
            &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
        )?)?;
        let tree = inspect(&linked)?.unwrap();
        assert!(tree.linked);
        assert_eq!(metadata_dirs(&tree.git_dir)?.len(), 2);
        let watch = MetadataWatch::open(&tree.git_dir)?;
        stdout(git(&main, &["branch", "other"])?)?;
        assert!(
            tokio::time::timeout(Duration::from_secs(8), watch.changed(tokio::time::sleep)).await?
        );
        assert!(
            inspect(&linked)?
                .unwrap()
                .local_branches
                .iter()
                .any(|s| s == "other")
        );
        stdout(git(&linked, &["switch", "other"])?)?;
        assert!(
            tokio::time::timeout(Duration::from_secs(8), watch.changed(tokio::time::sleep)).await?
        );
        assert_eq!(inspect(&linked)?.unwrap().branch.as_deref(), Some("other"));
        assert_eq!(inspect(&main)?.unwrap().branch.as_deref(), Some("main"));
        Ok(())
    }
}
