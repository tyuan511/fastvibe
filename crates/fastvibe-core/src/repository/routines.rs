//! Recurring local tasks. A due occurrence reserves one fresh chat without
//! changing the visible selection, even if two app windows poll together.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    Hourly,
    Daily,
    Weekly,
}
impl Cadence {
    fn hours(self) -> i64 {
        match self {
            Self::Hourly => 1,
            Self::Daily => 24,
            Self::Weekly => 168,
        }
    }
    fn parse(hours: i64) -> Result<Self> {
        Ok(match hours {
            1 => Self::Hourly,
            24 => Self::Daily,
            168 => Self::Weekly,
            _ => anyhow::bail!("无法识别的运行间隔"),
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Hourly => "每小时",
            Self::Daily => "每 24 小时",
            Self::Weekly => "每 7 天",
        }
    }
    fn interval(self) -> i64 {
        self.hours() * 3_600_000
    }
}
#[derive(Clone, Debug)]
pub struct Routine {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub prompt: String,
    pub cadence: Cadence,
    pub enabled: bool,
    pub next_ms: i64,
    pub last_session: Option<Uuid>,
}
pub struct RoutineLaunch {
    pub session_id: Uuid,
    pub prompt: String,
}
impl Repository {
    pub fn save_routine(
        &self,
        routine_id: Option<Uuid>,
        project: Uuid,
        name: &str,
        prompt: &str,
        cadence: Cadence,
        now: i64,
    ) -> Result<Uuid> {
        ensure!(
            !name.trim().is_empty() && !prompt.trim().is_empty(),
            "请输入名称和任务内容"
        );
        let id = routine_id.unwrap_or_else(Uuid::new_v4);
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            self.snapshot()?
                .projects
                .iter()
                .any(|p| p.id == project && !p.archived && !p.scratch),
            "请选择可用项目"
        );
        let next = now.saturating_add(cadence.interval());
        if routine_id.is_some() {
            ensure!(self.db.execute("UPDATE routines SET project_id=?2,name=?3,prompt=?4,
                   next_ms=CASE WHEN period_hours<>?5 THEN ?6 ELSE next_ms END,period_hours=?5 WHERE id=?1",
                 params![id.to_string(),project.to_string(),name.trim(),prompt.trim(),cadence.hours(),next])?==1,"例行任务已删除");
        } else {
            self.db.execute("INSERT INTO routines(id,project_id,name,prompt,period_hours,enabled,next_ms) VALUES(?,?,?,?,?,1,?)",
                 params![id.to_string(),project.to_string(),name.trim(),prompt.trim(),cadence.hours(),next])?;
        }
        tx.commit()?;
        Ok(id)
    }
    pub fn routines(&self) -> Result<Vec<Routine>> {
        let mut q=self.db.prepare("SELECT id,project_id,name,prompt,period_hours,enabled,next_ms,last_session FROM routines ORDER BY name COLLATE NOCASE,id")?;
        let mut rows = q.query([])?;
        let mut result = Vec::new();
        while let Some(r) = rows.next()? {
            result.push(Routine {
                id: r.get::<_, String>(0)?.parse()?,
                project_id: r.get::<_, String>(1)?.parse()?,
                name: r.get(2)?,
                prompt: r.get(3)?,
                cadence: Cadence::parse(r.get(4)?)?,
                enabled: r.get(5)?,
                next_ms: r.get(6)?,
                last_session: r
                    .get::<_, Option<String>>(7)?
                    .map(|s| s.parse())
                    .transpose()?,
            })
        }
        Ok(result)
    }
    pub fn enable_routine(&self, id: Uuid, enabled: bool, now: i64) -> Result<()> {
        ensure!(self.db.execute("UPDATE routines SET next_ms=CASE WHEN enabled=0 AND ?2=1 THEN ?3+period_hours*3600000 ELSE next_ms END,enabled=?2 WHERE id=?1",
            params![id.to_string(),enabled,now])?==1,"例行任务已删除");
        Ok(())
    }
    pub fn delete_routine(&self, id: Uuid) -> Result<()> {
        self.db
            .execute("DELETE FROM routines WHERE id=?", [id.to_string()])?;
        Ok(())
    }
    pub fn due_routines(&self, now: i64) -> Result<Vec<Uuid>> {
        let mut q=self.db.prepare("SELECT r.id FROM routines r JOIN projects p ON r.project_id=p.id
          WHERE r.enabled=1 AND r.next_ms<=? AND COALESCE(json_extract(p.payload,'$.archived'),0)=0 ORDER BY r.next_ms,r.id")?;
        let ids = q
            .query_map([now], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.into_iter().map(|s| Ok(s.parse()?)).collect()
    }
    pub fn launch_routine(
        &self,
        id: Uuid,
        now: i64,
        scheduled: bool,
    ) -> Result<Option<RoutineLaunch>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let row=tx.query_row("SELECT r.name,r.prompt,r.period_hours,r.next_ms,p.payload FROM routines r JOIN projects p ON p.id=r.project_id
            WHERE r.id=?1 AND (?2=0 OR (r.enabled=1 AND r.next_ms<=?3)) AND COALESCE(json_extract(p.payload,'$.archived'),0)=0",
            params![id.to_string(),scheduled,now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?))).optional()?;
        let Some((name, prompt, hours, previous, project)) = row else {
            return Ok(None);
        };
        let project: Project = serde_json::from_str(&project)?;
        let mut store = SessionStore::default();
        let mut session = store
            .create(project.id, HarnessId::Codex, project.path)
            .clone();
        session.routine_id = Some(id);
        session.title = name;
        session.draft = prompt.clone();
        session.updated_ms = now.max(0) as u64;
        self.put_session(&session)?;
        let interval = Cadence::parse(hours)?.interval();
        let next = if scheduled {
            now.saturating_add(interval - now.saturating_sub(previous) % interval)
        } else {
            previous
        };
        tx.execute(
            "UPDATE routines SET next_ms=?,last_session=? WHERE id=?",
            params![next, session.id.to_string(), id.to_string()],
        )?;
        tx.commit()?;
        Ok(Some(RoutineLaunch {
            session_id: session.id,
            prompt,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missed_runs_are_coalesced_and_never_steal_the_active_chat() -> Result<()> {
        let repo = Repository::memory()?;
        let p = repo.add_project(std::env::temp_dir())?;
        let chat = repo.create_session(p)?;
        let id = repo.save_routine(None, p, "Daily", "Summarize", Cadence::Daily, 0)?;
        let tick = Cadence::Daily.interval();
        let now = 3 * tick + 17;
        assert!(repo.due_routines(tick - 1)?.is_empty());
        assert_eq!(repo.due_routines(now)?, vec![id]);
        let launch = repo.launch_routine(id, now, true)?.unwrap();
        assert!(repo.launch_routine(id, now, true)?.is_none());
        assert_eq!(repo.routines()?[0].next_ms, 4 * tick);
        assert_eq!(repo.session(launch.session_id)?.draft, "Summarize");
        assert_eq!(repo.session(launch.session_id)?.routine_id, Some(id));
        assert_eq!(repo.session(chat)?.routine_id, None);
        assert_eq!(repo.snapshot()?.active_session, Some(chat));
        repo.enable_routine(id, false, now)?;
        assert!(repo.due_routines(5 * tick)?.is_empty());
        repo.enable_routine(id, true, 6 * tick)?;
        assert_eq!(repo.routines()?[0].next_ms, 7 * tick);
        repo.save_routine(
            Some(id),
            p,
            "Weekly",
            "List items",
            Cadence::Weekly,
            7 * tick,
        )?;
        assert_eq!(repo.routines()?[0].next_ms, 14 * tick);
        repo.archive(p, true, true)?;
        assert!(repo.due_routines(20 * tick)?.is_empty());
        assert!(repo.launch_routine(id, 20 * tick, false)?.is_none());
        repo.delete_routine(id)?;
        assert!(repo.routines()?.is_empty());
        Ok(())
    }
}
