//! The composer's recent projects and private working directories for projectless chats.
use super::*;
use std::fs;

impl Repository {
    pub fn recent_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.db.prepare(
            "SELECT p.payload FROM projects p LEFT JOIN project_visits v ON v.project_id=p.id
             WHERE NOT coalesce(p.payload ->> '$.archived',0) AND NOT coalesce(p.payload ->> '$.scratch',0)
             ORDER BY v.seq DESC, p.rowid DESC"
        )?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }

    pub(super) fn open_project_selection(
        &self,
        project: Uuid,
        session: Option<Uuid>,
    ) -> Result<()> {
        let tx = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        self.save_selection(Some(project), session)?;
        self.db.execute(
            "INSERT OR REPLACE INTO project_visits(project_id) VALUES(?)",
            [project.to_string()],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    pub(super) fn chat_project(&self, project: Option<Uuid>) -> Result<Project> {
        if let Some(id) = project {
            let raw: String = self.db.query_row(
                "SELECT payload FROM projects WHERE id=? AND NOT coalesce(payload ->> '$.archived',0)",
                [id.to_string()], |r| r.get(0)).context("项目不可用")?;
            return Ok(serde_json::from_str(&raw)?);
        }
        let saved: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM projects WHERE payload ->> '$.scratch'=1 LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = saved {
            return Ok(serde_json::from_str(&raw)?);
        }

        let path = match &self.backing {
            pane::Backing::File(db) => db.parent().context("无法定位工作区")?.join("scratch"),
            pane::Backing::Memory(_, directory) => {
                if directory.get().is_none() {
                    let _ = directory.set(tempfile::tempdir()?);
                }
                directory
                    .get()
                    .context("无法创建工作目录")?
                    .path()
                    .to_owned()
            }
            pane::Backing::Reader => anyhow::bail!("工作区为只读"),
        };
        let group = Project {
            id: Uuid::new_v4(),
            name: "无项目".into(),
            path,
            archived: false,
            scratch: true,
            checkout: Default::default(),
            worktree_settings: Default::default(),
        };
        self.put_project(&group)?;
        Ok(group)
    }

    pub fn create_chat(&self, project: Option<Uuid>) -> Result<Uuid> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let project = self.chat_project(project)?;
        let mut store = SessionStore::default();
        let mut s = store
            .create(project.id, HarnessId::Codex, project.path.clone())
            .clone();
        let directory = draft_directory(&project, &mut s)?;
        self.put_session(&s)?;
        self.open_project_selection(project.id, Some(s.id))?;
        tx.commit()?;
        if let Some(directory) = directory {
            let _ = directory.keep();
        }
        Ok(s.id)
    }

    /// A routing choice in a new-chat composer takes its unsent prompt, attachments and
    /// settings with it. Once there is a turn, selecting a project opens its new-chat page.
    pub fn choose_chat_project(&self, target: Option<Uuid>) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        // An open picker may outlive its folder.
        let project = target.map(|id| self.chat_project(Some(id))).transpose()?;
        if let Some(p) = &project {
            ensure!(p.scratch || p.path.is_dir(), "项目文件夹已不存在");
        }
        let snapshot = self.snapshot()?;
        let draft = snapshot.sessions.into_iter().find(|s| {
            Some(s.id) == snapshot.active_session
                && !s.archived
                && s.routine_id.is_none()
                && !s.state.is_active()
                && s.binding.is_none()
        });
        if let Some(mut s) = draft
            && !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id=?)",
                [s.id.to_string()],
                |r| r.get::<_, bool>(0),
            )?
        {
            let project = match project {
                Some(project) => project,
                None => self.chat_project(None)?,
            };
            if s.project_id == project.id {
                return Ok(());
            }
            ensure!(!s.checkout_pending(), "正在创建工作树");
            s.checkout = None;
            s.project_id = project.id;
            s.working_directory.clone_from(&project.path);
            s.slash_commands.clear();
            let directory = draft_directory(&project, &mut s)?;
            self.db.execute(
                "UPDATE sessions SET project_id=?,payload=? WHERE id=?",
                params![
                    s.project_id.to_string(),
                    serde_json::to_string(&s)?,
                    s.id.to_string()
                ],
            )?;
            // Other panes already displaying this draft follow the same session.
            self.db.execute("UPDATE preferences SET value=?1 WHERE key IN (
                SELECT substr(key,1,length(key)-length('active_session')) || 'active_project' FROM preferences
                WHERE (key='active_session' OR key GLOB 'pane.*.active_session') AND value=?2)",
                params![s.project_id.to_string(),s.id.to_string()])?;
            self.open_project_selection(project.id, Some(s.id))?;
            tx.commit()?;
            if let Some(directory) = directory {
                let _ = directory.keep();
            }
            return Ok(());
        }
        match target {
            Some(id) => self.open_project_selection(id, None)?,
            None => self.clear_selection()?,
        }
        tx.commit()?;
        Ok(())
    }
}

fn draft_directory(project: &Project, session: &mut Session) -> Result<Option<tempfile::TempDir>> {
    if !project.scratch {
        return Ok(None);
    }
    if let Some(path) = &session.scratch_directory {
        fs::create_dir_all(path)?;
        session.working_directory.clone_from(path);
        return Ok(None);
    }
    fs::create_dir_all(&project.path)?;
    let directory = tempfile::Builder::new()
        .prefix("chat-")
        .tempdir_in(&project.path)?;
    session.working_directory = directory.path().to_owned();
    session.scratch_directory = Some(session.working_directory.clone());
    Ok(Some(directory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::ImportedAttachment;

    #[test]
    fn a_projectless_chat_owns_its_folder_across_restart_and_siblings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("workspace.db");
        let repo = Repository::open(&path)?;
        let first = repo.create_chat(None)?;
        let a = repo.session(first)?;
        assert!(a.working_directory.is_dir());
        assert_eq!(a.scratch_directory.as_ref(), Some(&a.working_directory));
        let second = repo.create_chat(None)?;
        let b = repo.session(second)?;
        assert_eq!(a.project_id, b.project_id);
        assert_ne!(a.working_directory, b.working_directory);
        assert!(repo.recent_projects()?.is_empty());
        fs::write(a.working_directory.join("note"), "only in this chat")?;
        assert!(!b.working_directory.join("note").exists());
        let prepared = repo.prepare(first, "hello")?;
        assert_eq!(prepared.request.working_directory, a.working_directory);
        drop(repo);
        let repo = Repository::open(&path)?;
        assert_eq!(repo.session(first)?.working_directory, a.working_directory);
        assert!(a.working_directory.join("note").is_file());
        assert_eq!(
            repo.snapshot()?
                .projects
                .iter()
                .filter(|p| p.scratch)
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn choosing_a_project_moves_only_unsent_work_and_keeps_panes_consistent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let repo = Repository::open(dir.path().join("workspace.db"))?;
        let project = repo.register_project(dir.path().to_owned())?;
        let chat = repo.create_chat(None)?;
        let original = repo.session(chat)?;
        let peer = repo.for_pane(Uuid::new_v4())?;
        repo.draft(chat, "draft".into())?;
        repo.selection(
            chat,
            HarnessId::ClaudeCode,
            "selected".into(),
            ReasoningLevel::High,
        )?;
        repo.add_draft_attachments(chat, &[ImportedAttachment::text("memo", "keep me".into())?])?;
        repo.choose_chat_project(Some(project))?;
        assert_eq!(peer.snapshot()?.active_session, Some(chat));
        assert_eq!(peer.snapshot()?.active_project, Some(project));
        let draft = repo.session(chat)?;
        assert_eq!(draft.draft, "draft");
        assert_eq!(draft.draft_attachments.len(), 1);
        assert_eq!(draft.harness, HarnessId::ClaudeCode);
        assert_eq!(draft.model, "selected");
        assert_eq!(draft.working_directory, dir.path().canonicalize()?);
        repo.choose_chat_project(None)?;
        assert_eq!(
            repo.session(chat)?.working_directory,
            original.working_directory
        );
        let run = repo.prepare_draft(chat, "draft")?;
        assert_eq!(run.request.attachments.len(), 1);
        repo.choose_chat_project(Some(project))?;
        assert_eq!(repo.snapshot()?.active_session, None);
        assert_eq!(peer.snapshot()?.active_session, Some(chat));
        assert_eq!(repo.session(chat)?.project_id, original.project_id);
        assert_eq!(
            repo.run_directory(run.run_id)?,
            Some(original.working_directory)
        );
        Ok(())
    }

    #[test]
    fn recent_projects_follow_open_order_and_omit_archived_and_scratch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Repository::memory()?;
        let a = db.add_project(dir.path().into())?;
        let other = dir.path().join("other");
        fs::create_dir(&other)?;
        let b = db.add_project(other.clone())?;
        db.create_chat(None)?;
        let recent = || -> Result<Vec<Uuid>> {
            Ok(db.recent_projects()?.into_iter().map(|p| p.id).collect())
        };
        assert_eq!(recent()?, [b, a]);
        db.create_session(a)?;
        assert_eq!(recent()?, [a, b]);
        fs::remove_dir(&other)?;
        let saved = db.snapshot()?;
        assert!(db.choose_chat_project(Some(b)).is_err());
        assert_eq!(saved, db.snapshot()?);
        db.archive(b, true, true)?;
        assert_eq!(recent()?, [a]);
        Ok(())
    }
}
