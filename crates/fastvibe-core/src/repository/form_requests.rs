//! Restore the fields and page receipts which older message cards omitted.
use super::*;
use crate::harness::{model::*, projection};

const VERSION: &str = "mcp_form_requests_v1";

impl Repository {
    pub(super) fn restore_form_requests(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let mut runs = self.db.prepare(
            "SELECT DISTINCT r.id,r.session_id FROM events e JOIN runs r ON r.id=e.run_id
            WHERE e.payload ->> '$.RequestOpened.kind'='Elicitation'",
        )?;
        for ids in runs.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (run, session) = ids?;
            self.restore_run_forms(&run, &session)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn restore_run_forms(&self, run: &str, session: &str) -> Result<()> {
        let mut journal = self.db.prepare("SELECT payload FROM events WHERE run_id=? AND (
            payload ->> '$.RequestOpened.kind'='Elicitation' OR json_type(payload,'$.SessionReady')='text'
            OR json_type(payload,'$.Normalized.change.Interaction.body.Form')='object'
            OR json_type(payload,'$.Normalized.change.Session')='object'
            OR json_type(payload,'$.RequestResolved')='object'
            OR json_type(payload,'$.Normalized.change.InteractionReply')='object'
            OR json_type(payload,'$.Normalized.change.InteractionResolved')='object'
            OR json_type(payload,'$.Finished')='object'
            OR payload ->> '$.Protocol.name'='system/elicitation_complete') ORDER BY seq")?;
        let mut expected = ViewState::default();
        let mut openings = Vec::new();
        for raw in journal.query_map([run], |r| r.get::<_, String>(0))? {
            let event: AgentEvent = serde_json::from_str(&raw?)?;
            if let AgentEvent::Protocol(wire) = event {
                for change in projection::Projector::default().project_claude(&wire, &[], 0) {
                    if let AgentEvent::Normalized(change) = change {
                        expected.apply(&change);
                    }
                }
            } else if let Some(e) = projection::lifecycle(&event) {
                expected.apply(&e);
                if let Change::Interaction(input) = e.change {
                    openings.push((e.scope, input));
                }
            }
        }
        let mut saved = self.db.prepare(
            "SELECT seq,payload FROM view_events WHERE run_id=?
            AND json_type(payload,'$.change.Interaction.body.Form')='object' ORDER BY seq",
        )?;
        let mut rows = saved.query([run])?;
        let mut edits = Vec::new();
        for (scope, fresh) in openings {
            let Some(row) = rows.next()? else {
                return Ok(());
            };
            let old: NormalizedEvent = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            let Change::Interaction(record) = old.change else {
                return Ok(());
            };
            if record.id != fresh.id || old.scope != scope {
                return Ok(());
            }
            if record.body != fresh.body {
                edits.push((row.get::<_, i64>(0)?, serde_json::to_string(&fresh.body)?));
            }
        }
        if rows.next()?.is_some() {
            return Ok(());
        }
        drop(rows);
        for (seq, body) in edits {
            self.db.execute("UPDATE view_events SET payload=json_set(payload,'$.change.Interaction.body',json(?2)) WHERE seq=?1",
                params![seq,body])?;
        }
        let stored: String = self.db.query_row(
            "SELECT payload -> '$.interactions' FROM view_runs WHERE run_id=?",
            [run],
            |r| r.get(0),
        )?;
        let mut interactions: Vec<Scoped<Interaction>> = serde_json::from_str(&stored)?;
        let mut completions = Vec::new();
        for item in &mut interactions {
            let Some(other) = expected
                .interactions
                .iter()
                .find(|i| i.scope.same_owner(&item.scope) && i.value.id == item.value.id)
            else {
                continue;
            };
            if !matches!(item.value.body, InteractionBody::Form { .. }) {
                continue;
            }
            let mut body = other.value.body.clone();
            if let InteractionBody::Form {
                page: Some(page), ..
            } = &mut body
            {
                // Queue a separate event so an incremental reader sees the actual completion.
                // A server may reuse its page ID on a later request in the same run.
                let observed = matches!(&item.value.body, InteractionBody::Form {page:Some(p), ..}
                    if p.server == page.server && p.id == page.id && p.completed);
                if page.completed && !observed {
                    completions.push(NormalizedEvent {
                        scope: Scope {
                            request_id: Some(item.value.id.clone()),
                            ..item.scope.clone()
                        },
                        change: Change::FormPageCompleted {
                            server: page.server.clone(),
                            page_id: page.id.clone(),
                        },
                    });
                }
                page.completed = observed;
            }
            item.value.body = body;
        }
        self.db.execute("UPDATE view_runs SET payload=json_set(payload,'$.interactions',json(?2)) WHERE run_id=?1",
            params![run,serde_json::to_string(&interactions)?])?;
        for event in completions {
            self.record_view(run.parse()?, session.parse()?, &event)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{HarnessRequest, RequestKind, protocol::ProtocolEvent};
    use serde_json::json;

    #[test]
    fn old_cards_recover_schema_and_the_original_page_receipt_without_rewriting_the_journal()
    -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "forms")?.run_id;
        let mut replay = repo.session_view(chat)?;
        repo.apply(run, &AgentEvent::SessionReady("root".into()))?;
        let send = |id: &str, params| -> Result<()> {
            repo.apply(
                run,
                &AgentEvent::RequestOpened(HarnessRequest {
                    harness: HarnessId::ClaudeCode,
                    request_id: id.into(),
                    wire_id: json!(id),
                    method: "elicitation".into(),
                    kind: RequestKind::Elicitation,
                    params,
                }),
            )?;
            repo.apply(
                run,
                &AgentEvent::RequestResolved {
                    request_id: id.into(),
                },
            )
        };
        let page = json!({"mcp_server_name":"docs","elicitation_id":"common","url":"https://example.invalid/visit","mode":"url"});
        send("first", page.clone())?;
        let done = ProtocolEvent::claude(&json!({"type":"system","subtype":"elicitation_complete",
            "session_id":"root","mcp_server_name":"docs","elicitation_id":"common"}));
        // Old clients only journaled the wire notification.
        repo.apply(run, &AgentEvent::Protocol(done.clone()))?;
        repo.apply(run, &AgentEvent::Protocol(done))?;
        send("second", page)?;
        send(
            "fields",
            json!({"mcp_server_name":"docs","message":"Choose","requested_schema":{"type":"object",
            "properties":{"where":{"type":"string","oneOf":[{"const":"eu","title":"Europe"}]}}}}),
        )?;
        let key = run.to_string();
        let legacy = json!({"Form":{"supported":true,"url":null,"fields":[]}}).to_string();
        repo.db.execute(
            "UPDATE view_events SET payload=json_set(payload,'$.change.Interaction.body',json(?2))
            WHERE run_id=?1 AND json_type(payload,'$.change.Interaction.body.Form')='object'",
            params![key, legacy],
        )?;
        for idx in 0..3 {
            repo.db.execute(
                "UPDATE view_runs SET payload=json_set(payload,?2,json(?3)) WHERE run_id=?1",
                params![key, format!("$.interactions[{idx}].value.body"), legacy],
            )?;
        }
        let journal = || -> Result<Vec<(i64, String)>> {
            Ok(repo
                .db
                .prepare("SELECT seq,payload FROM events WHERE run_id=? ORDER BY seq")?
                .query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let original = journal()?;
        repo.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        repo.restore_views()?;
        let saved = repo.session_view(chat)?;
        let forms = &saved.runs[0].view.interactions;
        assert_eq!(forms.len(), 3);
        assert!(
            forms
                .iter()
                .all(|r| r.value.reply.is_none() && r.value.state == InteractionState::Resolved)
        );
        for (idx, expected) in [(0, true), (1, false)] {
            assert!(
                matches!(&forms[idx].value.body, InteractionBody::Form{page: Some(p), ..} if p.completed == expected)
            );
        }
        assert!(
            matches!(&forms[2].value.body, InteractionBody::Form{ server:Some(s), message:Some(m), fields, supported:true,..}
            if s == "docs" && m == "Choose" && fields[0].choice_label(0) == "Europe")
        );
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, saved);
        repo.restore_views()?;
        assert_eq!(saved, repo.session_view(chat)?);
        assert_eq!(original, journal()?);
        Ok(())
    }
}
