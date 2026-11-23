//! Side questions are owned by a chat, independently of its main runs and queue.
use super::*;
use crate::harness::side_chat::{SideQuestion, clipped};
pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS side_questions(
 id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
 question TEXT NOT NULL, quote TEXT NOT NULL, status TEXT NOT NULL,
 source TEXT NOT NULL, asked_ms INTEGER NOT NULL, ended_ms INTEGER, tokens INTEGER,
 steps TEXT NOT NULL DEFAULT '[]', answer TEXT NOT NULL DEFAULT '', error TEXT, cleared INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS side_by_session ON side_questions(session,cleared);
CREATE UNIQUE INDEX IF NOT EXISTS one_side_answer ON side_questions(session) WHERE status='answering';
CREATE TABLE IF NOT EXISTS side_drafts(
 session TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, text TEXT NOT NULL, quote TEXT NOT NULL);";

#[derive(Debug, Clone)]
pub struct SideEntry {
    pub id: Uuid,
    pub question: String,
    pub quote: String,
    pub state: RunState,
    pub context: SideContext,
    pub elapsed_ms: Option<i64>,
    pub tokens: Option<i64>,
    pub steps: Vec<String>,
    pub answer: String,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideContext {
    Native,
    Excerpt,
    Empty,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SideDraft {
    pub text: String,
    pub quote: String,
}
#[derive(Default)]
pub struct SideHistory {
    pub entries: Vec<SideEntry>,
    pub can_undo: bool,
}
fn question_text(q: &str, quote: &str) -> String {
    if quote.is_empty() {
        return q.to_owned();
    }
    let passage = quote
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{passage}\n\n{q}")
}
impl Repository {
    pub fn side_history(&self, session: Uuid) -> Result<SideHistory> {
        let session = session.to_string();
        let mut query = self.db.prepare("SELECT id,question,quote,status,answer,error,source,ended_ms-asked_ms,tokens,steps FROM side_questions WHERE session=? AND cleared=0 ORDER BY rowid")?;
        let entries = query
            .query_map([&session], |r| {
                let status: String = r.get(3)?;
                Ok(SideEntry {
                    id: r.get::<_, String>(0)?.parse().map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?,
                    question: r.get(1)?,
                    quote: r.get(2)?,
                    state: match status.as_str() {
                        "answering" => RunState::Running,
                        "answered" => RunState::Completed,
                        "stopped" => RunState::Stopped,
                        "interrupted" => RunState::Interrupted,
                        _ => RunState::Failed,
                    },
                    answer: r.get(4)?,
                    error: r.get(5)?,
                    context: match r.get::<_, String>(6)?.as_str() {
                        "native" => SideContext::Native,
                        "excerpt" => SideContext::Excerpt,
                        _ => SideContext::Empty,
                    },
                    elapsed_ms: r.get(7)?,
                    tokens: r.get(8)?,
                    steps: serde_json::from_str(&r.get::<_, String>(9)?).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            9,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let can_undo = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM side_questions WHERE session=? AND cleared=1)",
            [session],
            |r| r.get(0),
        )?;
        Ok(SideHistory { entries, can_undo })
    }

    pub fn side_draft(&self, session: Uuid) -> Result<SideDraft> {
        Ok(self
            .db
            .query_row(
                "SELECT text,quote FROM side_drafts WHERE session=?",
                [session.to_string()],
                |r| {
                    Ok(SideDraft {
                        text: r.get(0)?,
                        quote: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn save_side_draft(&self, session: Uuid, draft: &SideDraft) -> Result<()> {
        self.db.execute("INSERT INTO side_drafts(session,text,quote) VALUES(?1,?2,?3) ON CONFLICT(session) DO UPDATE SET text=excluded.text,quote=excluded.quote",
            params![session.to_string(),draft.text,draft.quote])?;
        Ok(())
    }

    pub fn prepare_side_question(
        &self,
        session: Uuid,
        question: &str,
        quote: &str,
    ) -> Result<(Uuid, SideQuestion)> {
        let question = question.trim();
        ensure!(!question.is_empty(), "请输入侧聊问题");
        let quote = clipped(quote.trim(), 2000);
        let tx = self.db.unchecked_transaction()?;
        let chat = self.session(session)?;
        ensure!(!chat.archived, "会话已归档");
        let prior = self.side_history(session)?;
        ensure!(
            !prior.entries.iter().any(|e| e.state.is_active()),
            "侧聊正在回答"
        );
        let mut previous = Vec::new();
        let mut remaining = 24_000;
        for e in prior
            .entries
            .iter()
            .rev()
            .filter(|e| e.state == RunState::Completed && !e.answer.is_empty())
            .take(20)
        {
            let q = question_text(&e.question, &e.quote);
            let size = q.encode_utf16().count() + e.answer.encode_utf16().count();
            if !previous.is_empty() && size > remaining {
                break;
            }
            let q = clipped(&q, remaining).to_owned();
            remaining -= q.encode_utf16().count();
            let answer = clipped(&e.answer, remaining).to_owned();
            remaining -= answer.encode_utf16().count();
            previous.push((q, answer));
        }
        previous.reverse();
        let parent = chat
            .binding
            .filter(|b| b.harness == chat.harness)
            .map(|b| b.remote_id);
        let mut main = Vec::new();
        if parent.is_none() || chat.history_pending {
            let mut remaining = 24_000;
            for m in self
                .messages(session)?
                .into_iter()
                .rev()
                .filter(|m| m.kind == ContentKind::Text && m.role != Role::Tool)
            {
                if remaining == 0 {
                    break;
                }
                let text = clipped(&m.content, remaining);
                remaining -= text.encode_utf16().count();
                main.push(format!("{:?}: {text}", m.role));
            }
            main.reverse();
        }
        let id = Uuid::new_v4();
        self.db.execute(
            "DELETE FROM side_questions WHERE session=? AND cleared=1",
            [session.to_string()],
        )?;
        let source = if parent.is_some() {
            "native"
        } else if main.is_empty() {
            "empty"
        } else {
            "excerpt"
        };
        self.db.execute("INSERT INTO side_questions(id,session,question,quote,status,source,asked_ms) VALUES(?1,?2,?3,?4,'answering',?5,?6)",params![id.to_string(),session.to_string(),question,quote,source,now_ms() as i64])?;
        self.db.execute("DELETE FROM side_questions WHERE id IN (SELECT id FROM side_questions WHERE session=? ORDER BY rowid DESC LIMIT -1 OFFSET 50)",[session.to_string()])?;
        tx.commit()?;
        Ok((
            id,
            SideQuestion {
                directory: chat.working_directory,
                parent,
                model: chat.model,
                question: question_text(question, quote),
                conversation: main.join("\n\n"),
                previous,
            },
        ))
    }

    pub fn apply_side_events(&self, id: Uuid, events: &[AgentEvent]) -> Result<()> {
        let answer = events.iter().rev().find_map(|e| match e {
            AgentEvent::MessageUpsert {
                role: Role::Assistant,
                kind: ContentKind::Text,
                text,
                append: false,
                ..
            } => Some(text),
            _ => None,
        });
        let finish = events.iter().find_map(|e| match e {
            AgentEvent::Finished { state, error } => Some((*state, error.as_deref())),
            _ => None,
        });
        let tx = self.db.unchecked_transaction()?;
        let key = id.to_string();
        for event in events {
            match event {
                AgentEvent::Notice { text, retry, .. } => {
                    let text = match retry {
                        Some(_) if text.is_empty() => "正在重试".to_owned(),
                        Some(_) => format!("正在重试 · {text}"),
                        None => text.clone(),
                    };
                    tx.execute("UPDATE side_questions SET steps=json_insert(steps,'$[#]',?2) WHERE id=?1 AND status='answering' AND json_array_length(steps)<8",params![key,text])?;
                }
                AgentEvent::Usage {
                    input_tokens,
                    output_tokens,
                    ..
                } if input_tokens.is_some() || output_tokens.is_some() => {
                    let used = input_tokens
                        .unwrap_or(0)
                        .saturating_add(output_tokens.unwrap_or(0));
                    tx.execute("UPDATE side_questions SET tokens=COALESCE(tokens,0)+?2 WHERE id=?1 AND status='answering'",params![key,i64::try_from(used)?])?;
                }
                _ => {}
            }
        }
        let (status, error) = match finish {
            None => ("answering", None),
            Some((RunState::Completed, _)) => ("answered", None),
            Some((RunState::Stopped, _)) => ("stopped", None),
            Some((RunState::Interrupted, e)) => ("interrupted", e),
            Some((_, e)) => ("failed", e),
        };
        self.db.execute("UPDATE side_questions SET answer=COALESCE(?2,answer), status=?3,error=?4,ended_ms=CASE WHEN ?3='answering' THEN NULL ELSE MAX(asked_ms,?5) END WHERE id=?1 AND status='answering' AND cleared=0",params![key,answer,status,error,now_ms() as i64])?;
        tx.commit()?;
        Ok(())
    }
    pub fn stop_side_question(&self, id: Uuid) -> Result<()> {
        self.apply_side_events(
            id,
            &[AgentEvent::Finished {
                state: RunState::Stopped,
                error: None,
            }],
        )
    }
    pub fn clear_side_history(&self, session: Uuid) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let key = session.to_string();
        tx.execute(
            "DELETE FROM side_questions WHERE session=?1 AND cleared=1 AND EXISTS(SELECT 1 FROM side_questions WHERE session=?1 AND cleared=0)",
            [&key],
        )?;
        tx.execute("UPDATE side_questions SET cleared=1,status=CASE WHEN status='answering' THEN 'stopped' ELSE status END WHERE session=?",[&key])?;
        tx.commit()?;
        Ok(())
    }
    pub fn undo_clear_side_history(&self, session: Uuid) -> Result<()> {
        self.db.execute(
            "UPDATE side_questions SET cleared=0 WHERE session=? AND cleared=1",
            [session.to_string()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn answer(text: &str) -> AgentEvent {
        AgentEvent::MessageUpsert {
            key: "side".into(),
            role: Role::Assistant,
            kind: ContentKind::Text,
            text: text.into(),
            append: false,
            final_: false,
            state: RunState::Running,
        }
    }
    fn finished() -> AgentEvent {
        AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        }
    }

    #[test]
    fn side_work_is_isolated_from_live_main_work_and_survives_reopening() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("data.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dir.path().into())?;
        let session = repo.create_session(project)?;
        let other = repo.create_session(project)?;
        let main = repo.prepare(session, "main question")?;
        repo.draft(session, "main draft".into())?;
        repo.queue_text(session, "for main later")?;
        let before = repo.session_view(session)?;
        let main_session = repo.session(session)?;
        let draft = SideDraft {
            text: "side draft".into(),
            quote: "excerpt".into(),
        };
        repo.save_side_draft(session, &draft)?;
        let (id, ask) = repo.prepare_side_question(session, "Why?", "first\nsecond")?;
        assert!(ask.conversation.contains("main question"));
        assert_eq!(ask.question, "> first\n> second\n\nWhy?");
        assert!(repo.prepare_side_question(session, "again", "").is_err());
        let pane = repo.for_pane(Uuid::new_v4())?;
        assert!(pane.side_history(other)?.entries.is_empty());
        assert_eq!(pane.side_draft(other)?, SideDraft::default());
        pane.apply_side_events(id, &[answer("local answer"), finished()])?;
        let (_, followup) = repo.prepare_side_question(session, "follow up", "")?;
        assert_eq!(followup.previous, [(ask.question, "local answer".into())]);
        assert_eq!(repo.session(session)?, main_session);
        assert_eq!(repo.session_view(session)?.cursor, before.cursor);
        assert_eq!(repo.messages(session)?.len(), 1);
        repo.apply(main.run_id, &finished())?;
        drop(pane);
        drop(repo);
        let reopened = Repository::open(&db)?;
        let h = reopened.side_history(session)?;
        assert_eq!(h.entries[0].answer, "local answer");
        assert_eq!(h.entries[0].state, RunState::Completed);
        assert_eq!(h.entries[1].state, RunState::Interrupted);
        assert_eq!(reopened.side_draft(session)?, draft);
        Ok(())
    }
    #[test]
    fn clear_undo_stop_and_late_output_never_revive_an_old_answer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let r = Repository::memory()?;
        let project = r.add_project(dir.path().into())?;
        let s = r.create_session(project)?;
        let (first, _) = r.prepare_side_question(s, "old", "")?;
        r.apply_side_events(first, &[answer("partial")])?;
        r.clear_side_history(s)?;
        r.clear_side_history(s)?;
        r.apply_side_events(first, &[answer("late"), finished()])?;
        assert!(r.side_history(s)?.can_undo);
        r.undo_clear_side_history(s)?;
        let h = r.side_history(s)?;
        assert_eq!(h.entries[0].answer, "partial");
        assert_eq!(h.entries[0].state, RunState::Stopped);
        r.clear_side_history(s)?;
        let (next, ctx) = r.prepare_side_question(s, "retry", "")?;
        assert!(ctx.previous.is_empty());
        r.undo_clear_side_history(s)?;
        r.stop_side_question(next)?;
        r.apply_side_events(next, &[answer("late"), finished()])?;
        let h = r.side_history(s)?;
        assert_eq!(h.entries.len(), 1);
        assert_eq!(h.entries[0].state, RunState::Stopped);
        assert!(h.entries[0].answer.is_empty());
        r.archive(s, false, true)?;
        assert!(r.prepare_side_question(s, "after archive", "").is_err());
        Ok(())
    }
}
