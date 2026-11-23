use super::*;
use crate::worktree::{
    actions::begin_write,
    draft::{self, Checkout, Choice, Removal, RemovalOutcome, RemovalReason},
};

impl Repository {
    pub fn review_worktree_removal(
        &self,
        id: Uuid,
        reason: RemovalReason,
    ) -> Result<Option<Removal>> {
        match self.removable_worktree(id, reason)? {
            Some(tree) => Removal::inspect(&tree),
            None => Ok(None),
        }
    }

    pub fn remove_worktree(
        &self,
        id: Uuid,
        reason: RemovalReason,
        review: &Removal,
        delete_branch: bool,
    ) -> Result<RemovalOutcome> {
        let validate = || {
            ensure!(
                self.removable_worktree(id, reason)?.as_ref() == Some(review.checkout()),
                "会话或工作树状态已改变，请重新检查"
            );
            Ok(())
        };
        validate()?;
        review
            .checkout()
            .verify_existing(Some(&review.checkout().branch))?;
        let _setup = super::worktree_setup::setup_lock(&review.checkout().path)?
            .context("工作树仍在准备中")?;
        review.remove(delete_branch, validate)
    }

    fn removable_worktree(&self, id: Uuid, reason: RemovalReason) -> Result<Option<Checkout>> {
        let session = self.session(id)?;
        let Some(tree) = session.checkout.as_ref() else {
            return Ok(None);
        };
        if reason == RemovalReason::Archived && !session.archived {
            return Ok(None);
        }
        ensure!(
            !session.state.is_active() && !session.checkout_pending(),
            "工作树准备或会话运行仍在进行"
        );
        ensure!(
            !matches!(
                self.worktree_setup(id)?,
                Some(WorktreeSetup::Pending | WorktreeSetup::Running | WorktreeSetup::Stopping)
            ),
            "工作树仍在准备中"
        );
        let shared = self.snapshot()?.sessions.iter().any(|other| {
            other.id != id
                && (!other.archived || other.state.is_active())
                && (other.working_directory.starts_with(&tree.path)
                    || other.checkout.as_ref().is_some_and(|c| c.path == tree.path))
        });
        if shared && reason != RemovalReason::Manual {
            return Ok(None);
        }
        ensure!(!shared, "还有会话在使用此工作树");
        Ok(session.checkout)
    }

    /// Release interrupted reservations at startup. If Git finished before the crash, adopt the
    /// registered worktree. Leave any checkout in a running process to its lock holder.
    pub(super) fn recover_checkouts(&self) -> Result<()> {
        let mut stmt = self.db.prepare(
            "SELECT payload FROM sessions
             WHERE payload ->> '$.checkout.path' <> payload ->> '$.working_directory'",
        )?;
        let pending = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for raw in pending {
            let s: Session = serde_json::from_str(&raw)?;
            let Some(tree) = s.checkout else { continue };
            let _guard = if tree.source.is_dir() {
                match begin_write(&tree.source) {
                    Ok(guard) => Some(guard),
                    Err(_) => continue,
                }
            } else {
                None
            };
            let current = self.session(s.id)?;
            if current.checkout.as_ref() == Some(&tree) && current.checkout_pending() {
                self.finish_checkout(
                    s.id,
                    &tree,
                    tree.path.is_dir() && tree.verify_existing(Some(&tree.branch)).is_ok(),
                )?;
            }
        }
        Ok(())
    }

    pub fn set_worktree_settings(
        &self,
        id: Uuid,
        settings: crate::worktree::settings::Settings,
    ) -> Result<()> {
        let settings = settings.normalized()?;
        let tx = self.immediate()?;
        let mut p = self.chat_project(Some(id))?;
        ensure!(!p.scratch, "请选择项目");
        p.worktree_settings = settings;
        self.put_project(&p)?;
        Ok(tx.commit()?)
    }

    pub fn set_checkout_choice(&self, project: Uuid, choice: Choice) -> Result<()> {
        let tx = self.immediate()?;
        let mut p = self.chat_project(Some(project))?;
        ensure!(!p.scratch, "请选择 Git 项目");
        p.checkout = choice;
        self.put_project(&p)?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_checkout_slug(&self, id: Uuid, slug: String) -> Result<()> {
        let tx = self.immediate()?;
        let mut s = self.session(id)?;
        ensure!(
            s.checkout.is_none() && !s.archived && self.is_new_chat(&s)?,
            "此会话已开始"
        );
        s.checkout_slug = slug;
        self.put_session(&s)?;
        tx.commit()?;
        Ok(())
    }

    fn is_new_chat(&self, s: &Session) -> Result<bool> {
        Ok(s.binding.is_none()
            && s.routine_id.is_none()
            && !s.state.is_active()
            && !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id=?)",
                [s.id.to_string()],
                |r| r.get::<_, bool>(0),
            )?)
    }

    // Reserve the exact branch, commit and directory before running Git. Slow file checkout
    // holds only the repository's Git-operation lock, never the database writer transaction.
    pub(super) fn ensure_worktree(
        &self,
        id: Uuid,
        input: &RunInput<'_>,
        expected: Option<(&Session, &Project)>,
    ) -> Result<PathBuf> {
        let s = self.session(id)?;
        let project = self.chat_project(Some(s.project_id))?;
        let existing = s.checkout.as_ref();
        if let Some((before, selected_project)) = expected {
            ensure!(
                s.project_id == before.project_id
                    && s.working_directory == before.working_directory
                    && s.checkout == before.checkout
                    && s.checkout_slug == before.checkout_slug
                    && s.draft == before.draft
                    && selected_project.id == project.id
                    && project.worktree_settings == selected_project.worktree_settings
                    && (existing.is_some() || project.checkout == selected_project.checkout),
                "草稿或工作树选择已更改，请重新发送"
            );
        }
        if existing.is_none()
            && (!project.checkout.enabled
                || project.scratch
                || s.working_directory != project.path
                || !self.is_new_chat(&s)?)
        {
            return Ok(s.working_directory);
        }
        ensure!(!s.archived && !s.state.is_active(), "会话已归档或正在运行");
        if let Some(tree) = existing
            && !s.checkout_pending()
            && tree.path.try_exists()?
        {
            tree.verify_existing(None)?;
            self.start_setup(tree, &project, false)?;
            return Ok(tree.path.clone());
        }
        let source = existing.map_or(project.path.as_path(), |c| c.source.as_path());
        let _guard = begin_write(source)?;
        let ready = existing.is_some() && !s.checkout_pending();
        let tree = if let Some(tree) = existing {
            tree.clone()
        } else {
            let prompt = match input {
                RunInput::Draft(text) | RunInput::Background(text) => *text,
                RunInput::Queued(key) => s
                    .queue
                    .iter()
                    .find(|i| i.id == *key)
                    .context("找不到排队消息")?
                    .prompt
                    .as_str(),
                _ => anyhow::bail!("找不到原来的工作树"),
            };
            ensure!(
                !prompt.trim().is_empty()
                    || !s.draft_attachments.is_empty()
                    || matches!(input, RunInput::Queued(_)),
                "请输入消息"
            );
            let tree = draft::plan(
                &project.path,
                &self.checkout_fallback(project.id)?,
                &project.checkout,
                &project.worktree_settings,
                &s.checkout_slug,
                prompt,
                id,
            )?;
            let tx = self.immediate()?;
            let mut latest = self.session(id)?;
            let latest_project = self.chat_project(Some(project.id))?;
            ensure!(
                latest.checkout.is_none()
                    && !latest.archived
                    && self.is_new_chat(&latest)?
                    && latest.working_directory == s.working_directory
                    && latest.project_id == project.id
                    && latest.checkout_slug == s.checkout_slug
                    && latest_project.checkout == project.checkout
                    && latest_project.worktree_settings == project.worktree_settings,
                "工作树选择已更改，请重新发送"
            );
            self.schedule_setup(project.id, &tree, false)?;
            latest.checkout = Some(tree.clone());
            self.put_session(&latest)?;
            tx.commit()?;
            tree
        };
        if let Err(error) = tree.materialize(ready) {
            if !ready {
                self.finish_checkout(id, &tree, false)?;
            }
            return Err(error);
        }
        if ready {
            self.schedule_setup(project.id, &tree, true)?;
        } else {
            self.finish_checkout(id, &tree, true)?;
        }
        drop(_guard);
        self.start_setup(&tree, &project, false)?;
        Ok(tree.path)
    }

    pub(super) fn checkout_fallback(&self, project: Uuid) -> Result<PathBuf> {
        let root = match &self.backing {
            pane::Backing::File(db) => db.parent().context("找不到工作区目录")?.to_owned(),
            pane::Backing::Memory(..) => std::env::temp_dir().join("fastvibe"),
            pane::Backing::Reader => anyhow::bail!("工作区为只读"),
        };
        Ok(root.join("worktrees").join(project.to_string()))
    }

    fn finish_checkout(&self, id: Uuid, tree: &Checkout, success: bool) -> Result<()> {
        let tx = self.immediate()?;
        let mut s = self.session(id)?;
        ensure!(s.checkout.as_ref() == Some(tree), "工作树选择已更改");
        if success {
            s.working_directory.clone_from(&tree.path);
            s.slash_commands.clear();
        } else {
            self.forget_setup(tree)?;
            s.checkout = None;
        }
        self.put_session(&s)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::ImportedAttachment;
    use crate::worktree::draft::Availability;
    use std::{fs, process::Command};

    #[test]
    fn forks_can_share_the_worktree_or_start_at_the_recorded_branch_tip() -> Result<()> {
        use crate::worktree::settings::Settings;
        use std::time::{Duration, Instant};
        let temp = tempfile::tempdir()?;
        let (repo, project, id, checkout) = removal_fixture(temp.path())?;
        let first = repo.latest_run_id(id)?.unwrap();
        fs::write(checkout.path.join("tracked"), "recorded branch tip")?;
        test_git(&checkout.path, &["add", "tracked"])?;
        test_git(
            &checkout.path,
            &["commit", "-m", "Committed since the first reply"],
        )?;
        test_git(&checkout.path, &["switch", "-c", "alternate"])?;
        fs::write(checkout.path.join("tracked"), "another branch")?;
        test_git(&checkout.path, &["commit", "-am", "Checked-out branch tip"])?;
        fs::write(checkout.path.join("tracked"), "uncommitted work")?;
        fs::write(
            checkout.path.join("private-draft"),
            "only in the original worktree",
        )?;

        fs::write(checkout.source.join("settings.local"), "project setup")?;
        repo.set_worktree_settings(
            project,
            Settings {
                copy: vec!["settings.local".into()],
                ..Default::default()
            },
        )?;
        let live = repo.prepare(id, "reply still running")?.run_id;
        assert_ne!(live, first);
        assert_eq!(repo.latest_forkable_run_id(id)?, Some(first));
        let source = repo.session(id)?;
        assert!(
            repo.create_session_fork(&source, live, ForkLocation::NewWorktree)
                .is_err()
        );

        let shared_id = repo.create_session_fork(&source, first, ForkLocation::Same)?;
        let shared = repo.session(shared_id)?;
        assert_eq!(shared.checkout.as_ref(), Some(&checkout));
        assert_eq!(shared.working_directory, checkout.path);
        assert_eq!(shared.title, format!("{}（分叉）", source.title));

        let own_id = repo.create_session_fork(&source, first, ForkLocation::NewWorktree)?;
        let own = repo.session(own_id)?;
        let tree = own.checkout.as_ref().unwrap();
        assert_eq!(tree.base, checkout.branch);
        assert_ne!(tree.branch, checkout.branch);
        assert_ne!(tree.path, checkout.path);
        assert_eq!(own.working_directory, tree.path);
        assert_eq!(own.title, format!("{}（分叉 1）", source.title));
        assert_eq!(
            fs::read_to_string(tree.path.join("tracked"))?,
            "recorded branch tip"
        );
        assert!(!tree.path.join("private-draft").exists());
        assert_eq!(
            fs::read_to_string(checkout.path.join("tracked"))?,
            "uncommitted work"
        );
        assert_eq!(repo.session_view(own_id)?.runs.len(), 1);
        assert_eq!(repo.session_view(shared_id)?.runs.len(), 1);
        assert!(repo.session(id)?.state.is_active());
        assert_eq!(repo.snapshot()?.active_session, Some(id));

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let setup = repo.worktree_setup(own_id)?;
            if setup == Some(WorktreeSetup::Ready) {
                break;
            }
            ensure!(
                !matches!(setup, Some(WorktreeSetup::Failed(_))) && Instant::now() < deadline,
                "fork preparation: {setup:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read_to_string(tree.path.join("settings.local"))?,
            "project setup"
        );
        assert_eq!(
            repo.prepare(own_id, "continue in the fork")?
                .request
                .working_directory,
            tree.path
        );
        Ok(())
    }

    #[test]
    fn a_fork_that_cannot_be_saved_discards_its_new_checkout_and_branch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (repo, _, id, checkout) = removal_fixture(temp.path())?;
        let source = repo.session(id)?;
        let run = repo.latest_forkable_run_id(id)?.unwrap();
        let git_output = |args: &[&str]| -> Result<Vec<u8>> {
            let output = Command::new("git")
                .current_dir(&checkout.source)
                .args(args)
                .output()?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(output.stdout)
        };
        let trees = git_output(&["worktree", "list", "--porcelain"])?;
        let branches = git_output(&["for-each-ref", "refs/heads"])?;
        repo.db.execute_batch("CREATE TRIGGER reject_forks BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'test rejection'); END;")?;

        let error = repo
            .create_session_fork(&source, run, ForkLocation::NewWorktree)
            .unwrap_err();
        assert!(format!("{error:#}").contains("test rejection"));
        assert_eq!(git_output(&["worktree", "list", "--porcelain"])?, trees);
        assert_eq!(git_output(&["for-each-ref", "refs/heads"])?, branches);
        assert_eq!(repo.snapshot()?.sessions.len(), 1);
        assert_eq!(repo.snapshot()?.active_session, Some(id));
        assert_eq!(repo.worktree_setup(id)?, Some(WorktreeSetup::Ready));
        Ok(())
    }

    #[test]
    fn archived_worktree_review_rechecks_edits_and_shared_sessions_and_keeps_the_branch()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (repo, project, id, checkout) = removal_fixture(temp.path())?;
        assert!(
            repo.review_worktree_removal(id, RemovalReason::Archived)?
                .is_none()
        );
        let other = repo.create_session(project)?;
        repo.set_working_directory(other, &checkout.path)?;
        repo.edit_sessions(&[id], SessionEdit::Archive(true))?;
        assert!(
            repo.review_worktree_removal(id, RemovalReason::Archived)?
                .is_none()
        );
        assert!(
            repo.review_worktree_removal(id, RemovalReason::Manual)
                .is_err()
        );
        repo.set_working_directory(other, &checkout.source)?;

        let changed = checkout.path.join("draft.txt");
        fs::write(&changed, "draft")?;
        let ignored = checkout.path.join("local-only/nested/ignored.txt");
        fs::create_dir_all(ignored.parent().unwrap())?;
        fs::write(checkout.source.join(".git/info/exclude"), "local-only/\n")?;
        fs::write(&ignored, "local")?;
        let review = repo
            .review_worktree_removal(id, RemovalReason::Archived)?
            .unwrap();
        assert_eq!(review.changes(), 2);
        assert!(!review.can_delete_branch());
        fs::write(&ignored, "revised local")?;
        assert!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, false)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&ignored)?, "revised local");

        let review = repo
            .review_worktree_removal(id, RemovalReason::Archived)?
            .unwrap();
        assert!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, true)
                .is_err()
        );
        repo.edit_sessions(&[id], SessionEdit::Archive(false))?;
        assert!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, false)
                .is_err()
        );
        repo.edit_sessions(&[id], SessionEdit::Archive(true))?;
        assert!(matches!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, false)?,
            RemovalOutcome::FolderRemoved
        ));
        assert_eq!(checkout.availability()?, Availability::Missing);
        assert!(
            repo.review_worktree_removal(id, RemovalReason::Archived)?
                .is_none()
        );
        assert!(repo.session(id)?.archived);
        repo.edit_sessions(&[id], SessionEdit::Archive(false))?;
        let next = repo.prepare(id, "Resume from the retained branch")?;
        assert_eq!(next.request.working_directory, checkout.path);
        assert_eq!(checkout.availability()?, Availability::Present);
        Ok(())
    }

    #[test]
    fn branch_deletion_requires_integration_and_preserves_the_archived_chat() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (repo, _, id, checkout) = removal_fixture(temp.path())?;
        fs::write(checkout.path.join("feature.txt"), "feature")?;
        test_git(&checkout.path, &["add", "feature.txt"])?;
        test_git(&checkout.path, &["commit", "-m", "feature"])?;
        repo.edit_sessions(&[id], SessionEdit::Archive(true))?;
        let review = repo
            .review_worktree_removal(id, RemovalReason::Archived)?
            .unwrap();
        assert_eq!(review.changes(), 0);
        assert_eq!(review.unpushed(), 1);
        assert!(!review.can_delete_branch());
        assert!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, true)
                .is_err()
        );
        assert!(checkout.path.exists());

        test_git(&checkout.source, &["merge", "--squash", &checkout.branch])?;
        test_git(&checkout.source, &["commit", "-m", "squashed feature"])?;
        let review = repo
            .review_worktree_removal(id, RemovalReason::Archived)?
            .unwrap();
        assert!(review.can_delete_branch());
        assert!(matches!(
            repo.remove_worktree(id, RemovalReason::Archived, &review, true)?,
            RemovalOutcome::FolderAndBranchRemoved
        ));
        assert_eq!(checkout.availability()?, Availability::BranchGone);
        let session = repo.session(id)?;
        assert!(session.archived);
        assert_eq!(session.checkout, Some(checkout));
        Ok(())
    }

    #[test]
    fn deleting_chat_keeps_its_worktree_when_shared_or_left_on_disk() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (repo, project, id, checkout) = removal_fixture(temp.path())?;
        let other = repo.create_session(project)?;
        let local = checkout.path.join("uncommitted.txt");
        fs::write(&local, "keep working")?;
        let review = repo
            .review_worktree_removal(id, RemovalReason::Deleting)?
            .unwrap();
        assert_eq!(review.changes(), 1);
        repo.set_working_directory(other, &checkout.path)?;
        assert!(
            repo.review_worktree_removal(id, RemovalReason::Deleting)?
                .is_none()
        );
        assert!(
            repo.remove_worktree(id, RemovalReason::Deleting, &review, false)
                .is_err()
        );
        repo.edit_sessions(
            &[id],
            SessionEdit::Delete {
                include_archived: false,
            },
        )?;
        assert!(repo.session(id).is_err());
        assert_eq!(repo.session(other)?.working_directory, checkout.path);
        assert_eq!(checkout.availability()?, Availability::Present);
        assert_eq!(fs::read_to_string(local)?, "keep working");
        Ok(())
    }

    fn removal_fixture(parent: &Path) -> Result<(Repository, Uuid, Uuid, Checkout)> {
        let repo = Repository::memory()?;
        let project = repo.add_project(init(parent)?)?;
        repo.set_checkout_choice(
            project,
            Choice {
                enabled: true,
                base: None,
            },
        )?;
        let session = repo.create_session(project)?;
        let first = repo.prepare(session, "Create a disposable worktree")?;
        repo.apply(
            first.run_id,
            &AgentEvent::Finished {
                state: crate::harness::RunState::Completed,
                error: None,
            },
        )?;
        let checkout = repo.session(session)?.checkout.unwrap();
        Ok((repo, project, session, checkout))
    }

    fn test_git(directory: &Path, args: &[&str]) -> Result<()> {
        let mut config = vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        config.extend(args);
        let output = Command::new("git")
            .current_dir(directory)
            .args(config)
            .output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    #[test]
    fn missing_checkout_resumes_from_the_existing_branch_tip_and_refuses_a_deleted_branch()
    -> Result<()> {
        use crate::{
            harness::RunState,
            worktree::{self, draft::Availability},
        };
        let temp = tempfile::tempdir()?;
        let root = init(temp.path())?;
        let database = Repository::memory()?;
        let project = database.add_project(root.clone())?;
        database.set_checkout_choice(
            project,
            Choice {
                enabled: true,
                base: None,
            },
        )?;
        let session = database.create_session(project)?;
        let first = database.prepare(session, "Create isolated worktree")?;
        let finish = |run| {
            database.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
        };
        finish(first.run_id)?;
        let checkout = database
            .session(session)?
            .checkout
            .context("Missing checkout")?;
        assert_eq!(checkout.availability()?, Availability::Present);
        let git = |directory: &Path, args: &[&str]| -> Result<()> {
            let output = Command::new("git")
                .current_dir(directory)
                .args(args)
                .output()?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(())
        };
        git(
            &checkout.path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "A later commit",
            ],
        )?;
        let tip = worktree::inspect(&checkout.path)?.unwrap().oid.unwrap();
        assert_ne!(tip, checkout.oid);
        fs::remove_dir_all(&checkout.path)?;
        assert_eq!(checkout.availability()?, Availability::Missing);
        let next = database.prepare(session, "Keep working")?;
        assert_eq!(next.request.working_directory, checkout.path);
        let restored = worktree::inspect(&checkout.path)?.unwrap();
        assert_eq!(restored.oid, Some(tip));
        assert_eq!(restored.branch.as_deref(), Some(checkout.branch.as_str()));
        assert_eq!(checkout.availability()?, Availability::Present);
        finish(next.run_id)?;
        git(
            &root,
            &["worktree", "remove", "--", checkout.path.to_str().unwrap()],
        )?;
        git(
            &root,
            &["branch", "--delete", "--force", "--", &checkout.branch],
        )?;
        assert_eq!(checkout.availability()?, Availability::BranchGone);
        assert!(
            format!(
                "{:#}",
                database.prepare(session, "Send again").err().unwrap()
            )
            .contains("工作树分支不存在")
        );
        assert!(!checkout.path.exists());
        assert_eq!(database.session(session)?.checkout, Some(checkout));
        Ok(())
    }

    fn init(parent: &Path) -> Result<PathBuf> {
        let path = parent.join("repo");
        fs::create_dir(&path)?;
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "first",
            ],
        ] {
            let out = Command::new("git").current_dir(&path).args(args).output()?;
            ensure!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(path.canonicalize()?)
    }

    #[cfg(unix)]
    #[test]
    fn project_settings_copy_once_run_in_the_checkout_and_retry_a_failed_first_send() -> Result<()>
    {
        use crate::worktree::settings::Settings;
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = init(tmp.path())?;
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside)?;
        let tracked = root.join("tracked");
        fs::write(&tracked, "base")?;
        symlink(&outside, root.join("redirect"))?;
        let git = |args: &[&str]| -> Result<()> {
            let out = Command::new("git")
                .current_dir(&root)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()?;
            ensure!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        git(&["add", "tracked", "redirect"])?;
        git(&["commit", "-m", "base"])?;
        fs::write(tracked, "dirty source")?;
        fs::remove_file(root.join("redirect"))?;
        fs::create_dir(root.join("redirect"))?;
        fs::write(root.join("redirect/secret"), "keep inside")?;
        fs::write(root.join(".env"), "test=1")?;
        fs::write(root.join("more"), "hello")?;
        fs::write(
            root.join(".worktreeinclude"),
            "# Local files
.env
config-link
outside-link
.git/config
../outside
redirect
tracked
",
        )?;
        symlink(".env", root.join("config-link"))?;
        symlink(&outside, root.join("outside-link"))?;
        let db = tmp.path().join("state.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(root.clone())?;
        let id = repo.create_session(project)?;
        repo.set_checkout_choice(
            project,
            Choice {
                enabled: true,
                base: None,
            },
        )?;
        let mut settings = Settings {
            branch_template: "{type}/{issue}-{slug}".into(),
            copy: vec!["more".into()],
            setup: Some("cat .env; echo setup-failed >&2; exit 7".into()),
            wait: true,
        };
        repo.set_worktree_settings(project, settings.clone())?;
        repo.draft(id, "Write docs".into())?;
        assert!(repo.prepare(id, "Write docs").is_err());
        let saved = repo.session(id)?;
        let tree = saved.checkout.as_ref().unwrap();
        assert_eq!(tree.branch, "feat/write-docs");
        assert_eq!(saved.working_directory, tree.path);
        assert_eq!(saved.draft, "Write docs");
        assert!(repo.session_view(id)?.runs.is_empty());
        assert_eq!(fs::read_to_string(tree.path.join("tracked"))?, "base");
        assert_eq!(fs::read_to_string(tree.path.join("more"))?, "hello");
        assert_eq!(
            fs::read_link(tree.path.join("config-link"))?,
            Path::new(".env")
        );
        assert!(fs::symlink_metadata(tree.path.join("outside-link")).is_err());
        assert!(!outside.join("secret").exists());
        assert!(matches!(
            repo.worktree_setup(id)?,
            Some(WorktreeSetup::Failed(_))
        ));
        // Simulate a process lost after it wrote output but before it published the exit status.
        repo.db.execute(
            "UPDATE worktree_setup SET state='running' WHERE path=?",
            [tree.path.to_str()],
        )?;
        let reopened = Repository::open(&db)?;
        assert_eq!(
            reopened.worktree_setup(id)?,
            Some(WorktreeSetup::Failed("上次工作树准备已中断".into()))
        );
        let output = reopened.worktree_setup_output(id)?;
        assert!(output.contains("test=1") && output.contains("setup-failed"));
        fs::write(tree.path.join(".env"), "local edit")?;
        settings.setup=Some(r#"test "$PWD" = "$FASTVIBE_WORKTREE_PATH" && test -f "$FASTVIBE_PROJECT_PATH/.env" && echo done >> initialized"#.into());
        reopened.set_worktree_settings(project, settings)?;
        assert!(reopened.prepare(id, "Write docs").is_err());
        reopened.resolve_worktree_setup(id, SetupAction::Retry)?;
        let run = reopened.prepare(id, "Write docs")?;
        assert_eq!(run.request.working_directory, tree.path);
        assert_eq!(reopened.worktree_setup(id)?, Some(WorktreeSetup::Ready));
        assert_eq!(fs::read_to_string(tree.path.join(".env"))?, "local edit");
        assert_eq!(
            fs::read_to_string(tree.path.join("initialized"))?,
            "done
"
        );
        assert!(!root.join("initialized").exists());
        reopened.apply(
            run.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        reopened.prepare(id, "again")?;
        assert_eq!(
            fs::read_to_string(tree.path.join("initialized"))?,
            "done
"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wait_setting_controls_first_delivery_and_skip_stops_an_active_command() -> Result<()> {
        use crate::worktree::settings::Settings;
        use std::time::{Duration, Instant};
        for wait in [false, true] {
            let tmp = tempfile::tempdir()?;
            let root = init(tmp.path())?;
            let db = tmp.path().join("state.db");
            let repo = Repository::open(&db)?;
            let project = repo.add_project(root)?;
            let id = repo.create_session(project)?;
            repo.set_checkout_choice(
                project,
                Choice {
                    enabled: true,
                    base: None,
                },
            )?;
            repo.set_worktree_settings(
                project,
                Settings {
                    setup: Some("echo waiting; sleep 25; echo unexpected > late".into()),
                    wait,
                    ..Default::default()
                },
            )?;
            let worker = repo.worker_connection()?;
            let task = std::thread::spawn(move || worker.prepare(id, "Start"));
            let deadline = Instant::now() + Duration::from_secs(10);
            while !repo.worktree_setup_output(id)?.contains("waiting") {
                ensure!(Instant::now() < deadline, "setup did not publish");
                std::thread::sleep(Duration::from_millis(25));
            }
            if wait {
                // A second connection's startup recovery leaves the worker holding the lock alone.
                assert_eq!(
                    Repository::open(&db)?.worktree_setup(id)?,
                    Some(WorktreeSetup::Running)
                );
                assert!(!task.is_finished());
                assert!(repo.session_view(id)?.runs.is_empty());
            } else {
                assert_eq!(repo.session_view(id)?.runs.len(), 1);
            }
            repo.resolve_worktree_setup(id, SetupAction::Skip)?;
            let prepared = task.join().unwrap()?;
            while repo.worktree_setup(id)? != Some(WorktreeSetup::Ready) {
                ensure!(Instant::now() < deadline, "skip did not finish");
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(prepared.request.working_directory.is_dir());
            assert!(!prepared.request.working_directory.join("late").exists());
        }
        Ok(())
    }

    #[test]
    fn invalid_base_name_or_stale_job_keeps_the_draft_and_attachments() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = init(temp.path())?;
        let repo = Repository::open(temp.path().join("db"))?;
        let project = repo.add_project(root.clone())?;
        let chat = repo.create_session(project)?;
        repo.draft(chat, "Add docs".into())?;
        repo.add_draft_attachments(chat, &[ImportedAttachment::text("note", "keep".into())?])?;
        let missing = Choice {
            enabled: true,
            base: Some("refs/heads/missing".into()),
        };
        repo.set_checkout_choice(project, missing.clone())?;
        assert!(repo.prepare(chat, "Add docs").is_err());
        let choice = Choice {
            enabled: true,
            base: None,
        };
        repo.set_checkout_choice(project, choice.clone())?;
        repo.set_checkout_slug(chat, "bad name".into())?;
        assert!(repo.prepare(chat, "Add docs").is_err());
        let draft = repo.session(chat)?;
        assert!(draft.checkout.is_none());
        assert_eq!(draft.draft, "Add docs");
        assert_eq!(draft.draft_attachments.len(), 1);
        assert!(repo.session_view(chat)?.runs.is_empty());
        repo.set_checkout_slug(chat, String::new())?;
        let expected = repo.session(chat)?;
        let selected_project = repo.chat_project(Some(project))?;
        let worker = repo.worker_connection()?;
        repo.draft(chat, "New draft".into())?;
        assert!(
            worker
                .prepare_matching_draft(&expected, &selected_project, "Add docs")
                .is_err()
        );
        assert!(!temp.path().join("repo-worktrees").exists());
        let ready = repo.prepare(chat, "New draft")?;
        let s = repo.session(chat)?;
        assert_eq!(s.checkout.unwrap().branch, "fastvibe/new-draft");
        assert_eq!(ready.request.attachments.len(), 1);
        assert_eq!(ready.request.working_directory, s.working_directory);
        Ok(())
    }

    #[test]
    fn a_checkout_interrupted_before_binding_is_adopted_only_if_registered() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = init(temp.path())?;
        let db = temp.path().join("db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(root.clone())?;
        let choice = Choice {
            enabled: true,
            base: None,
        };
        repo.set_checkout_choice(project, choice.clone())?;
        for created in [false, true] {
            let id = repo.create_session(project)?;
            let mut s = repo.session(id)?;
            let tree = draft::plan(
                &root,
                temp.path(),
                &choice,
                &Default::default(),
                "",
                "处理界面",
                id,
            )?;
            assert!(tree.branch.starts_with("fastvibe/session-"));
            s.checkout = Some(tree.clone());
            repo.put_session(&s)?;
            if created {
                tree.materialize(false)?;
            }
            let reopened = Repository::open(&db)?;
            let saved = reopened.session(id)?;
            assert!(!saved.checkout_pending());
            assert_eq!(saved.checkout.is_some(), created);
            assert_eq!(
                saved.working_directory,
                if created { tree.path } else { root.clone() }
            );
        }
        // A different branch can be registered at the reserved path before the next startup.
        // It belongs to the user and must never receive the pending prompt.
        let id = repo.create_session(project)?;
        let mut s = repo.session(id)?;
        let tree = draft::plan(
            &root,
            temp.path(),
            &choice,
            &Default::default(),
            "",
            "another",
            id,
        )?;
        s.checkout = Some(tree.clone());
        repo.put_session(&s)?;
        let foreign = Command::new("git")
            .current_dir(&root)
            .args(["worktree", "add", "-b", "someone-else", "--"])
            .arg(&tree.path)
            .output()?;
        ensure!(
            foreign.status.success(),
            "{}",
            String::from_utf8_lossy(&foreign.stderr)
        );
        assert!(tree.materialize(false).is_err());
        let reopened = Repository::open(&db)?;
        assert!(reopened.session(id)?.checkout.is_none());
        assert_eq!(reopened.session(id)?.working_directory, root);
        assert_eq!(
            crate::worktree::current_branch(&tree.path)?.as_deref(),
            Some("someone-else")
        );
        Ok(())
    }
}
