//! Older projections omitted the association between an approval and its proposed changes.
//! Rebuild just those approval bodies from the original requests, in cursor order.
use super::*;
use crate::harness::{HarnessRequest, model::*};
use std::collections::{HashMap, VecDeque};

const APPROVAL_PREVIEW_VERSION: &str = "approval_preview_version_1";

impl Repository {
    pub(super) fn restore_approval_previews(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?)",
            [APPROVAL_PREVIEW_VERSION],
            |r| r.get::<_, bool>(0),
        )? {
            let mut runs = tx.prepare("SELECT DISTINCT run_id FROM events WHERE payload ->> '$.RequestOpened.kind'='Permission'")?;
            for run in runs.query_map([], |r| r.get::<_, String>(0))? {
                self.restore_run_approvals(&run?)?;
            }
            self.preference(APPROVAL_PREVIEW_VERSION, "true")?;
        }
        tx.commit()?;
        Ok(())
    }

    fn restore_run_approvals(&self, run: &str) -> Result<()> {
        let mut requests: HashMap<String, VecDeque<Interaction>> = HashMap::new();
        let mut raw = self.db.prepare("SELECT payload -> '$.RequestOpened' FROM events WHERE run_id=? AND payload ->> '$.RequestOpened.kind'='Permission' ORDER BY seq")?;
        for request in raw.query_map([run], |r| r.get::<_, String>(0))? {
            let request: HarnessRequest = serde_json::from_str(&request?)?;
            requests
                .entry(request.request_id.clone())
                .or_default()
                .push_back(request.interaction());
        }
        let mut events = self.db.prepare("SELECT seq,payload FROM view_events WHERE run_id=? AND (
            json_type(payload,'$.change.Tool') IS NOT NULL OR json_type(payload,'$.change.Interaction.body.Permission') IS NOT NULL
            OR json_type(payload,'$.change.InteractionReply') IS NOT NULL OR json_type(payload,'$.change.InteractionResolved') IS NOT NULL
            OR json_type(payload,'$.change.Settled') IS NOT NULL) ORDER BY seq")?;
        let mut view = ViewState::default();
        let mut updates = Vec::new();
        for event in
            events.query_map([run], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        {
            let (seq, data) = event?;
            let mut event: NormalizedEvent = serde_json::from_str(&data)?;
            if let Change::Interaction(old) = &mut event.change
                && let Some(mut fresh) = requests.get_mut(&old.id).and_then(VecDeque::pop_front)
            {
                // Preserve the choices actually offered by the old client.
                if let (
                    InteractionBody::Permission {
                        choices: previous, ..
                    },
                    InteractionBody::Permission { choices: new, .. },
                ) = (&old.body, &mut fresh.body)
                {
                    *new = previous
                        .iter()
                        .map(|c| new.iter().find(|n| n.id == c.id).unwrap_or(c).clone())
                        .collect();
                }
                old.body = fresh.body;
                updates.push((seq, serde_json::to_string(&event)?));
            }
            view.apply(&event);
        }
        if updates.is_empty() {
            return Ok(());
        }
        for (seq, data) in updates {
            self.db.execute(
                "UPDATE view_events SET payload=?2 WHERE seq=?1",
                params![seq, data],
            )?;
        }
        let current: String =
            self.db
                .query_row("SELECT payload FROM view_runs WHERE run_id=?", [run], |r| {
                    r.get(0)
                })?;
        let mut snapshot: ViewState = serde_json::from_str(&current)?;
        for stored in &mut snapshot.interactions {
            if let Some(replayed) = view
                .interactions
                .iter()
                .find(|r| r.value.id == stored.value.id && r.scope.same_owner(&stored.scope))
            {
                stored.value.body = replayed.value.body.clone();
            }
        }
        self.db.execute(
            "UPDATE view_runs SET payload=?2 WHERE run_id=?1",
            params![run, serde_json::to_string(&snapshot)?],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{RequestKind, ToolStatus};
    use serde_json::json;

    #[test]
    fn old_approvals_restore_only_the_proposal_before_the_reply_with_stable_cursors() -> Result<()>
    {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "edit")?.run_id;
        let mut replay = repo.session_view(session)?;
        let request = HarnessRequest {
            harness: HarnessId::Codex,
            request_id: "9".into(),
            wire_id: json!(9),
            kind: RequestKind::Permission,
            method: "item/fileChange/requestApproval".into(),
            params: json!({"threadId":"s","turnId":"turn","itemId":"f"}),
        };
        repo.apply(run, &AgentEvent::RequestOpened(request))?;
        let emit = |diff: &str| {
            let mut item = ToolView::new("f".into());
            item.status = ToolStatus::Running;
            item.files.push(FileChange {
                path: "added".into(),
                old_path: None,
                kind: FileChangeKind::Add,
                diff: Some(diff.into()),
                before: None,
                after: None,
            });
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope: Scope {
                        session_id: Some("s".into()),
                        turn_id: Some("turn".into()),
                        ..Default::default()
                    },
                    change: Change::Tool(Box::new(item)),
                })),
            )
        };
        emit("one\ntwo\n")?;
        repo.apply(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::InteractionReply {
                id: "9".into(),
                reply: InteractionReply::Choice("deny".into()),
            }))),
        )?;
        emit("later")?;
        repo.apply(
            run,
            &AgentEvent::RequestResolved {
                request_id: "9".into(),
            },
        )?;
        let before = repo.session_view(session)?;
        let legacy = "$.change.Interaction.body.Permission";
        repo.db.execute("UPDATE view_events SET payload=json_remove(payload,?2||'.files',?2||'.call') WHERE run_id=?1",params![run.to_string(),legacy])?;
        repo.db.execute("UPDATE view_runs SET payload=json_remove(payload,'$.interactions[0].value.body.Permission.files','$.interactions[0].value.body.Permission.call') WHERE run_id=?",[run.to_string()])?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?",
            [APPROVAL_PREVIEW_VERSION],
        )?;
        repo.restore_views()?;
        let restored = repo.session_view(session)?;
        assert_eq!(before, restored);
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, restored);
        let i = &restored.runs[0].view.interactions[0].value;
        assert_eq!(i.reply, Some(InteractionReply::Choice("deny".into())));
        let InteractionBody::Permission { files, .. } = &i.body else {
            panic!()
        };
        assert_eq!(files[0].after.as_deref(), Some("one\ntwo\n"));
        assert!(files[0].diff.is_none());
        Ok(())
    }
}
