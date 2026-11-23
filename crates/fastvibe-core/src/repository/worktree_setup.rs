use super::*;
use crate::worktree::{self, draft::Checkout, prepare, settings::Settings};
use std::fs::{File, OpenOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeSetup {
    Pending,
    Running,
    Stopping,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy)]
pub enum SetupAction {
    Retry,
    Skip,
}

impl Repository {
    pub fn resolve_worktree_setup(&self, id: Uuid, action: SetupAction) -> Result<()> {
        let session = self.session(id)?;
        let project = self.chat_project(Some(session.project_id))?;
        self.resolve_selected_setup(&session, &project, action)
    }

    pub fn resolve_selected_setup(
        &self,
        expected: &Session,
        project: &Project,
        action: SetupAction,
    ) -> Result<()> {
        let tree = expected.checkout.as_ref().context("此会话没有工作树")?;
        let s = self.session(expected.id)?;
        ensure!(
            !s.archived
                && s.checkout.as_ref() == Some(tree)
                && s.working_directory == tree.path
                && s.project_id == project.id,
            "会话的工作位置已更改"
        );
        let latest = self.chat_project(Some(s.project_id))?;
        ensure!(
            !latest.archived && latest.worktree_settings == project.worktree_settings,
            "工作树设置已更改，请重新操作"
        );
        match action {
            SetupAction::Retry => {
                tree.verify_existing(None)?;
                self.start_setup(tree, &latest, true)
            }
            SetupAction::Skip => {
                let n = self.db.execute(
                    "UPDATE worktree_setup
                     SET state=CASE state WHEN 'running' THEN 'stopping' ELSE 'ready' END,error=''
                     WHERE state IN ('failed','running') AND path=?1 AND path=(
                         SELECT payload ->> '$.checkout.path' FROM sessions WHERE id=?2
                     )",
                    params![tree.path.to_str(), s.id.to_string()],
                )?;
                ensure!(n == 1, "工作树准备状态已改变");
                Ok(())
            }
        }
    }

    pub(super) fn schedule_setup(
        &self,
        project: Uuid,
        tree: &Checkout,
        copy_only: bool,
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO worktree_setup(path,project_id,state,copy_only) VALUES (?1,?2,'pending',?3)
             ON CONFLICT(path) DO UPDATE SET state='pending',error='',output='',copy_only=excluded.copy_only",
            params![tree.path.to_str().context("工作树路径无法保存")?,project.to_string(),copy_only],
        )?;
        Ok(())
    }
    pub(super) fn forget_setup(&self, tree: &Checkout) -> Result<()> {
        self.db.execute(
            "DELETE FROM worktree_setup WHERE path=?",
            [tree.path.to_str()],
        )?;
        Ok(())
    }
    pub fn worktree_setup(&self, id: Uuid) -> Result<Option<WorktreeSetup>> {
        let state = self
            .db
            .query_row(
                "SELECT w.state,w.error FROM worktree_setup w
             JOIN sessions s ON w.path=(s.payload ->> '$.checkout.path') WHERE s.id=?",
                [id.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        state
            .map(|(state, error)| {
                Ok(match state.as_str() {
                    "pending" => WorktreeSetup::Pending,
                    "running" => WorktreeSetup::Running,
                    "stopping" => WorktreeSetup::Stopping,
                    "ready" => WorktreeSetup::Ready,
                    "failed" => WorktreeSetup::Failed(error),
                    _ => anyhow::bail!("无法识别工作树准备状态"),
                })
            })
            .transpose()
    }
    pub fn worktree_setup_tail(&self, id: Uuid) -> Result<String> {
        Ok(self.db.query_row("SELECT substr(w.output,-4096) FROM worktree_setup w JOIN sessions s ON w.path=(s.payload ->> '$.checkout.path') WHERE s.id=?", [id.to_string()],|r|r.get(0)).optional()?.unwrap_or_default())
    }
    pub fn worktree_setup_output(&self, id: Uuid) -> Result<String> {
        Ok(self.db.query_row(
            "SELECT w.output FROM worktree_setup w JOIN sessions s ON w.path=(s.payload ->> '$.checkout.path') WHERE s.id=?",
            [id.to_string()], |r| r.get(0),
        ).optional()?.unwrap_or_default())
    }
    pub(super) fn start_setup(
        &self,
        tree: &Checkout,
        project: &Project,
        retry: bool,
    ) -> Result<()> {
        self.launch_worktree_setup(
            tree,
            project,
            retry,
            project.worktree_settings.wait || retry,
        )
    }

    /// A fork is already stored and can be opened while its new worktree prepares.
    pub(super) fn start_fork_setup(&self, tree: &Checkout, project: &Project) {
        if let Err(error) = self.launch_worktree_setup(tree, project, false, false) {
            let _ = self.db.execute(
                "UPDATE worktree_setup SET state='failed',error=? WHERE path=? AND state='pending'",
                params![format!("{error:#}"), tree.path.to_str()],
            );
        }
    }

    fn launch_worktree_setup(
        &self,
        tree: &Checkout,
        project: &Project,
        retry: bool,
        wait: bool,
    ) -> Result<()> {
        let path = tree.path.to_str().context("无法读取工作树路径")?;
        let mut settings = project.worktree_settings.clone();
        let state = self
            .db
            .query_row(
                "SELECT state,error,copy_only FROM worktree_setup WHERE path=?",
                [path],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((state, error, copy_only)) = state else {
            return Ok(());
        }; // Existing checkouts predate preparation.
        if retry {
            ensure!(state == "failed", "工作树准备状态已改变");
        }
        match state.as_str() {
            "ready" => return Ok(()),
            "running" | "stopping" if !settings.wait => return Ok(()),
            "running" | "stopping" => anyhow::bail!("工作树正在准备"),
            "failed" if !retry && settings.wait => anyhow::bail!("{error}"),
            "failed" if !retry => return Ok(()),
            _ => {}
        }
        if copy_only {
            settings.setup = None;
        }
        let guard = setup_lock(&tree.path)?.context("工作树正在准备")?;
        let worker = self.worker_connection()?;
        let n = self.db.execute(
            "UPDATE worktree_setup SET state='running',error='',output='' WHERE path=? AND state=?",
            params![path, state],
        )?;
        ensure!(n == 1, "工作树准备状态已改变");
        let checkout = tree.clone();
        let launch = std::thread::Builder::new()
            .name("worktree-setup".into())
            .spawn(move || worker.run_setup(&checkout, &settings, guard));
        let task = match launch {
            Ok(task) => task,
            Err(e) => {
                self.fail_setup(path, &e.to_string())?;
                return Err(e.into());
            }
        };
        if wait {
            return task
                .join()
                .map_err(|_| anyhow::anyhow!("工作树准备意外终止"))?;
        }
        // Detached preparations publish their terminal state to the same database row.
        Ok(())
    }

    fn run_setup(&self, tree: &Checkout, settings: &Settings, _lock: File) -> Result<()> {
        let path = tree.path.to_str().context("无法读取工作树路径")?;
        let stopped = || -> Result<bool> {
            Ok(!self
                .db
                .query_row(
                    "SELECT state='running' FROM worktree_setup WHERE path=?",
                    [path],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false))
        };
        let result = (|| {
            let mut last = std::time::Instant::now();

            prepare::copy_files(tree, &settings.copy, || {
                if last.elapsed() < std::time::Duration::from_millis(100) {
                    return Ok(false);
                }
                last = std::time::Instant::now();
                stopped()
            })
            .context("复制项目本地文件失败")?;
            if let Some(command) = &settings.setup
                && !stopped()?
            {
                prepare::run_setup(tree, command, stopped, |out| {
                    self.db.execute(
                        "UPDATE worktree_setup SET output=? WHERE path=? AND state='running'",
                        params![out, path],
                    )?;
                    Ok(())
                })?;
            }
            anyhow::Ok(())
        })();
        let tx = self.immediate()?;
        if self.db.execute(
            "UPDATE worktree_setup SET state='ready',error='' WHERE path=? AND state='stopping'",
            [path],
        )? == 1
        {
            tx.commit()?;
            return Ok(());
        }
        match result {
            Ok(()) => {
                self.db.execute(
                    "UPDATE worktree_setup SET state='ready' WHERE path=? AND state='running'",
                    [path],
                )?;
            }
            Err(e) => {
                self.fail_setup(path, &format!("{e:#}"))?;
                tx.commit()?;
                return Err(e);
            }
        }
        Ok(tx.commit()?)
    }
    fn fail_setup(&self, path: &str, message: &str) -> Result<()> {
        self.db.execute(
            "UPDATE worktree_setup SET state='failed',error=? WHERE path=? AND state='running'",
            params![message, path],
        )?;
        Ok(())
    }

    pub(super) fn recover_setup(&self) -> Result<()> {
        let mut stmt = self
            .db
            .prepare("SELECT path FROM worktree_setup WHERE state IN ('running','stopping')")?;
        let paths = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for p in paths {
            let path = Path::new(&p);
            // The process doing the work owns this lock until the terminal state is persisted.
            let _guard = if path.is_dir() {
                match setup_lock(path) {
                    Ok(Some(lock)) => Some(lock),
                    Ok(None) => continue,
                    Err(_) => None,
                }
            } else {
                None
            };
            self.fail_setup(&p, "上次工作树准备已中断")?;
            self.db.execute(
                "UPDATE worktree_setup SET state='ready' WHERE path=? AND state='stopping'",
                [&p],
            )?;
        }
        Ok(())
    }
}

pub(super) fn setup_lock(path: &Path) -> Result<Option<File>> {
    let dir = worktree::actions::git_directory(path)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("fastvibe-setup.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}
