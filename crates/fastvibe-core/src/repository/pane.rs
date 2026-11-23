//! Each pane has its own selection and reads the same authoritative workspace.
use super::*;
use rusqlite::OpenFlags;

#[derive(Clone)]
pub(super) enum Backing {
    File(PathBuf),
    Memory(
        String,
        std::sync::Arc<std::sync::OnceLock<tempfile::TempDir>>,
    ),
    Reader,
}

pub(super) fn selection_keys(slot: Option<Uuid>) -> [String; 2] {
    ["active_project", "active_session"].map(|key| match slot {
        Some(slot) => format!("pane.{slot}.{key}"),
        None => key.to_owned(),
    })
}

impl Repository {
    /// Connect to the running workspace without triggering startup recovery.
    /// A new pane inherits its source's selection, including an empty selection.
    pub fn for_pane(&self, slot: Uuid) -> Result<Self> {
        let mut repo = self.worker_connection()?;
        let [src_project, src_session] = selection_keys(self.slot);
        let [project, session] = selection_keys(Some(slot));
        repo.db.execute(
            "INSERT OR IGNORE INTO preferences(key,value) VALUES
             (?1,COALESCE((SELECT value FROM preferences WHERE key=?3),'')),
             (?2,COALESCE((SELECT value FROM preferences WHERE key=?4),''))",
            params![project, session, src_project, src_session],
        )?;
        repo.slot = Some(slot);
        Ok(repo)
    }

    /// Open a non-recovering connection suitable for a background checkout.
    pub fn worker_connection(&self) -> Result<Self> {
        Self::connect_worker(self.backing.clone(), self.slot)
    }

    /// Open an existing workspace for background maintenance without startup recovery.
    pub fn open_worker(path: impl AsRef<Path>) -> Result<Self> {
        Self::connect_worker(Backing::File(path.as_ref().to_path_buf()), None)
    }

    fn connect_worker(backing: Backing, slot: Option<Uuid>) -> Result<Self> {
        let db = match &backing {
            Backing::File(path) => {
                Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?
            }
            Backing::Memory(uri, _) => Connection::open(uri)?,
            Backing::Reader => anyhow::bail!("A read-only repository cannot create panes"),
        };
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
        Ok(Self { db, backing, slot })
    }

    pub fn forget_pane(&self, slot: Uuid) -> Result<()> {
        self.db.execute(
            "DELETE FROM preferences WHERE key IN (?1,?2)",
            selection_keys(Some(slot)),
        )?;
        Ok(())
    }

    pub(super) fn save_selection(
        &self,
        project: Option<Uuid>,
        session: Option<Uuid>,
    ) -> Result<()> {
        let [project_key, session_key] = selection_keys(self.slot);
        self.db.execute(
            "INSERT INTO preferences(key,value) VALUES (?1,?2),(?3,?4)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![
                project_key,
                project.map(|id| id.to_string()).unwrap_or_default(),
                session_key,
                session.map(|id| id.to_string()).unwrap_or_default(),
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_panes_share_data_but_each_slot_keeps_its_selection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let main = Repository::memory()?;
        let project = main.add_project(dir.path().into())?;
        let first = main.create_session(project)?;
        let slot = Uuid::new_v4();
        let pane = main.for_pane(slot)?;
        assert_eq!(pane.snapshot()?.active_session, Some(first));
        let second = pane.create_session(project)?;
        assert_eq!(main.snapshot()?.active_session, Some(first));
        assert_eq!(main.session(second)?.project_id, project);

        let nested_slot = Uuid::new_v4();
        let nested = pane.for_pane(nested_slot)?;
        assert_eq!(nested.snapshot()?.active_session, Some(second));
        pane.clear_selection()?;
        assert_eq!(main.for_pane(slot)?.snapshot()?.active_project, None);
        assert_eq!(nested.snapshot()?.active_session, Some(second));
        drop(pane);
        main.forget_pane(slot)?;
        assert_eq!(main.for_pane(slot)?.snapshot()?.active_session, Some(first));
        assert_eq!(nested.snapshot()?.active_session, Some(second));
        assert!(Repository::memory()?.snapshot()?.projects.is_empty());
        drop(main);
        assert_eq!(nested.session(first)?.project_id, project);
        Ok(())
    }

    #[test]
    fn restart_restores_each_panes_own_project_session_and_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let pane_dir = dir.path().join("second");
        std::fs::create_dir(&pane_dir)?;
        let main = Repository::open(&path)?;
        let project = main.add_project(dir.path().into())?;
        let chat = main.create_session(project)?;
        let slot = Uuid::new_v4();
        let pane = main.for_pane(slot)?;
        let other_project = pane.add_project(pane_dir)?;
        let other_chat = pane.create_session(other_project)?;
        let run = pane.prepare(other_chat, "pane message")?.run_id;
        pane.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        drop(pane);
        drop(main);

        let main = Repository::open(&path)?;
        let pane = main.for_pane(slot)?;
        let main_selection = main.snapshot()?;
        let pane_selection = pane.snapshot()?;
        assert_eq!(
            (main_selection.active_project, main_selection.active_session),
            (Some(project), Some(chat))
        );
        assert_eq!(
            (pane_selection.active_project, pane_selection.active_session),
            (Some(other_project), Some(other_chat))
        );
        assert_eq!(pane.session_view(other_chat)?.runs[0].run_id, run);
        assert_eq!(main.messages(other_chat)?[0].content, "pane message");
        Ok(())
    }

    #[test]
    fn simultaneous_session_submissions_commit_only_one_run() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let main = Repository::open(dir.path().join("state.db"))?;
        let project = main.add_project(dir.path().into())?;
        let chat = main.create_session(project)?;
        let peer = main.for_pane(Uuid::new_v4())?;
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let result = std::thread::scope(|scope| {
            let peer_gate = gate.clone();
            let peer_run = scope.spawn(move || {
                peer_gate.wait();
                peer.prepare(chat, "peer")
            });
            gate.wait();
            let main_run = main.prepare(chat, "main");
            [main_run, peer_run.join().unwrap()]
        });
        assert_eq!(result.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            result
                .into_iter()
                .filter_map(Result::err)
                .any(|e| e.to_string().contains("already running"))
        );
        assert_eq!(main.session_view(chat)?.runs.len(), 1);
        Ok(())
    }
}
