use super::*;
use fastvibe_core::repository::SessionEdit;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reply {
    Main(Uuid),
    Side(Uuid),
}

impl Reply {
    fn session(self) -> Uuid {
        match self {
            Self::Main(id) | Self::Side(id) => id,
        }
    }
}

/// Capture the replies a user is being asked to stop. A turn started while
/// the confirmation dialog is open needs its own confirmation.
pub struct ArchivePlan {
    ids: Vec<Uuid>,
    replies: HashMap<Uuid, Reply>,
}

impl ArchivePlan {
    pub fn running_count(&self) -> usize {
        self.replies.len()
    }
    pub fn sessions(&self) -> &[Uuid] {
        &self.ids
    }
}

pub struct PendingArchive {
    shared: Rc<Shared>,
    waiting: HashMap<Uuid, Reply>,
    pub archived: Vec<Uuid>,
}

impl PendingArchive {
    pub fn is_finished(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Invoked on terminal delivery (including disconnect), before advancing
    /// the queue. A session closes once its main and side replies have settled.
    pub fn settled(&mut self, controller: &Controller, run: Uuid) -> Result<()> {
        let Some(reply) = self.waiting.remove(&run) else {
            return Ok(());
        };
        let id = reply.session();
        if self.waiting.values().any(|r| r.session() == id) {
            return Ok(());
        }
        self.shared.archiving.borrow_mut().remove(&id);
        ensure!(
            controller.archive_plan(&[id])?.running_count() == 0,
            "会话已开始新的回复，请重新选择归档"
        );
        self.archived.extend(
            controller
                .repo
                .edit_sessions(&[id], SessionEdit::Archive(true))?,
        );
        Ok(())
    }
}

impl Drop for PendingArchive {
    fn drop(&mut self) {
        let mut closing = self.shared.archiving.borrow_mut();
        for reply in self.waiting.values() {
            closing.remove(&reply.session());
        }
    }
}

impl Controller {
    pub fn archiving(&self, id: Uuid) -> bool {
        self.shared.archiving.borrow().contains(&id)
    }

    pub fn archive_plan(&self, ids: &[Uuid]) -> Result<ArchivePlan> {
        let mut replies = HashMap::new();
        let runs = self.running();
        for &id in ids {
            let chat = self.repo.session(id)?;
            ensure!(
                !self.preparing_checkout(id) && !chat.checkout_pending(),
                "会话正在准备工作树"
            );
            if let Some((&run, _)) = runs.iter().find(|(_, r)| r.session_id == id) {
                replies.insert(run, Reply::Main(id));
            } else {
                ensure!(!chat.state.is_active(), "会话尚未停止");
            }
        }
        for (&run, side) in self.shared.side_runs.borrow().iter() {
            if ids.contains(&side.session) {
                replies.insert(run, Reply::Side(side.session));
            }
        }
        Ok(ArchivePlan {
            ids: ids.to_vec(),
            replies,
        })
    }

    pub fn begin_archive(&mut self, approved: &ArchivePlan) -> Result<PendingArchive> {
        if let Some(message) = approved.ids.iter().find_map(|id| self.session_closing(*id)) {
            anyhow::bail!("{message}");
        }
        let current = self.archive_plan(&approved.ids)?;
        ensure!(
            current
                .replies
                .iter()
                .all(|(run, reply)| approved.replies.get(run) == Some(reply)),
            "会话已开始新的回复，请重新选择归档"
        );
        let live: HashSet<_> = current.replies.values().map(|r| r.session()).collect();
        let idle: Vec<_> = current
            .ids
            .into_iter()
            .filter(|id| !live.contains(id))
            .collect();
        // Mark side replies stopped before committing any archive; subsequent
        // wire updates cannot overwrite a cancelled side answer.
        for (&run, reply) in &current.replies {
            if matches!(reply, Reply::Side(_)) {
                self.stop_side(run)?;
            }
        }
        let archived = self.repo.edit_sessions(&idle, SessionEdit::Archive(true))?;
        for (&run, reply) in &current.replies {
            if matches!(reply, Reply::Main(_)) {
                self.stop(run)?;
            }
        }
        self.shared.archiving.borrow_mut().extend(live);
        Ok(PendingArchive {
            shared: self.shared.clone(),
            waiting: current.replies,
            archived,
        })
    }
}
