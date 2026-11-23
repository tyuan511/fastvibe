//! A nonblocking question belongs to its original turn. Its answer can travel
//! with a running turn or start a later one in the same native conversation.
use super::*;
use crate::{
    harness::model::{
        Change, Interaction, InteractionBody, InteractionReply, InteractionResponse,
        InteractionState, NormalizedEvent, Scope, Scoped, ViewState,
    },
    session::QueuedQuestionReply,
};
use std::collections::BTreeMap;

fn answer_summary(
    questions: &[crate::harness::model::Question],
    answers: &BTreeMap<String, Vec<String>>,
) -> String {
    questions
        .iter()
        .filter_map(|q| {
            answers
                .get(&q.id)
                .map(|values| format!("{}\n{}", q.text, values.join("、")))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl Repository {
    pub(super) fn followup_request(
        &self,
        session: Uuid,
        run: Uuid,
        id: &str,
    ) -> Result<Scoped<Interaction>> {
        let raw: String = self.db.query_row(
            "SELECT v.payload FROM view_runs v JOIN runs r ON r.id=v.run_id WHERE r.session_id=?1 AND r.id=?2",
            params![session.to_string(), run.to_string()], |row| row.get(0))?;
        serde_json::from_str::<ViewState>(&raw)?
            .interactions
            .into_iter()
            .find(|i| i.value.id == id && i.value.followup.is_some())
            .context("找不到这道问题")
    }

    /// A skip settles locally. Other answers enter the regular durable send queue.
    pub fn queue_question_answer(
        &self,
        session: Uuid,
        run: Uuid,
        id: &str,
        answers: BTreeMap<String, Vec<String>>,
    ) -> Result<Option<Uuid>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut chat = self.session(session)?;
        let project_archived: bool = tx.query_row(
            "SELECT COALESCE(json_extract(payload, '$.archived'), 0) FROM projects WHERE id=?",
            [chat.project_id.to_string()],
            |r| r.get(0),
        )?;
        ensure!(!chat.archived && !project_archived, "请先恢复会话和项目");
        let request = self.followup_request(session, run, id)?;
        let target = request.value.followup.as_ref().context("问题无法投递")?;
        ensure!(
            chat.harness == target.binding.harness
                && chat.binding.as_ref() == Some(&target.binding),
            "此问题所属的会话已更改"
        );
        ensure!(
            !chat
                .queue
                .iter()
                .flat_map(|q| &q.question_reply)
                .any(|r| r.run_id == run && r.request_id == id),
            "回答正在等待发送"
        );
        let response = InteractionResponse::Answers(answers);
        request.value.validate_response(&response)?;
        let receipt = request
            .value
            .recordable_reply(&response)
            .context("回答格式无效")?;
        let (InteractionBody::Questions(questions), InteractionResponse::Answers(answers)) =
            (&request.value.body, response)
        else {
            anyhow::bail!("此请求不接受问题回答")
        };
        if answers.is_empty() {
            self.record_question_answer(session, run, &request.scope, id, receipt)?;
            tx.commit()?;
            return Ok(None);
        }
        let wire = crate::harness::question_reply_text(target, questions, &answers)?;
        let summary = answer_summary(questions, &answers);
        let key = Uuid::new_v4();
        chat.queue.push(QueuedPrompt {
            id: key,
            prompt: summary,
            attachments: vec![],
            question_reply: Some(QueuedQuestionReply {
                run_id: run,
                request_id: id.into(),
                binding: target.binding.clone(),
                wire,
                receipt,
            }),
        });
        self.put_session(&chat)?;
        tx.commit()?;
        Ok(Some(key))
    }

    pub(super) fn acknowledge_question(
        &self,
        session: Uuid,
        reply: &QueuedQuestionReply,
    ) -> Result<()> {
        let request = self.followup_request(session, reply.run_id, &reply.request_id)?;
        if request.value.state == InteractionState::Pending {
            self.record_question_answer(
                session,
                reply.run_id,
                &request.scope,
                &reply.request_id,
                reply.receipt.clone(),
            )?;
        }
        Ok(())
    }

    fn record_question_answer(
        &self,
        session: Uuid,
        run: Uuid,
        scope: &Scope,
        id: &str,
        reply: InteractionReply,
    ) -> Result<()> {
        for change in [
            Change::InteractionReply {
                id: id.into(),
                reply,
            },
            Change::InteractionResolved {
                id: id.into(),
                state: InteractionState::Resolved,
            },
        ] {
            self.record_view(
                run,
                session,
                &NormalizedEvent {
                    scope: scope.clone(),
                    change,
                },
            )?;
        }
        Ok(())
    }
}

impl Repository {
    /// Upgrade the original text-only snapshots in place. The transcript uses
    /// the message's original position for the card and keeps its source events.
    pub(super) fn restore_followup_questions(&self) -> Result<()> {
        use crate::harness::protocol::ProtocolEvent;
        const VERSION: &str = "async-question-cards-v1";
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?)",
            [VERSION],
            |r| r.get::<_, bool>(0),
        )? {
            let mut stmt = tx.prepare(
                "SELECT e.run_id,r.session_id,e.payload -> '$.Protocol.payload'
                 FROM events e JOIN runs r ON r.id=e.run_id
                 WHERE e.payload ->> '$.Protocol.harness'='codex'
                 AND e.payload ->> '$.Protocol.name' IN ('item/started','item/completed','turn/completed')
                 AND (e.payload ->> '$.Protocol.payload.params.item.delivery'='async'
                     OR EXISTS(SELECT 1 FROM json_each(e.payload,'$.Protocol.payload.params.turn.items') i
                               WHERE i.value ->> '$.delivery'='async')
                     OR instr(e.payload,'send_user_message_question_reply')>0)
                 ORDER BY e.seq")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let run: Uuid = row.get_ref(0)?.as_str()?.parse()?;
                let session: Uuid = row.get_ref(1)?.as_str()?.parse()?;
                let value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
                let mut chat = self.session(session)?;
                let count = chat.queue.len();
                self.reconcile_question_frame(run, &mut chat, &ProtocolEvent::codex(&value), true)?;
                if count != chat.queue.len() {
                    self.put_session(&chat)?;
                }
            }
            self.preference(VERSION, "true")?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn reconcile_question_frame(
        &self,
        run: Uuid,
        chat: &mut Session,
        wire: &crate::harness::protocol::ProtocolEvent,
        backfill: bool,
    ) -> Result<()> {
        let session = chat.id;
        let params = &wire.payload["params"];
        let items = match wire.name.as_str() {
            "turn/completed" => params["turn"]["items"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            "item/started" | "item/completed" => std::slice::from_ref(&params["item"]),
            _ => return Ok(()),
        };
        let Some(owner) = wire.scope.session_id.as_deref() else {
            return Ok(());
        };
        for item in items {
            // A turn snapshot may include both a previously unseen ask and its reply.
            if (backfill || wire.name == "turn/completed")
                && let Some(request) = crate::harness::followup_question(item, &wire.scope)
            {
                let (root, exists): (Option<String>, bool) = self.db.query_row(
                    "SELECT payload ->> '$.remote_session_id',
                        EXISTS(SELECT 1 FROM json_each(payload,'$.interactions') i WHERE i.value ->> '$.value.id'=?2)
                     FROM view_runs WHERE run_id=?1", params![run.to_string(), request.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
                if wire.scope.is_root(root.as_deref()) && !exists {
                    let mut scope = wire.scope.clone();
                    scope.item_id = item["id"].as_str().map(str::to_owned);
                    self.record_view(
                        run,
                        session,
                        &NormalizedEvent {
                            scope,
                            change: Change::Interaction(request),
                        },
                    )?;
                }
            }
            if let Some(groups) = crate::harness::echoed_question_answers(owner, item) {
                for (id, answers) in groups {
                    self.reconcile_question_echo(chat, run, &id, answers)?;
                }
            }
        }
        Ok(())
    }

    fn reconcile_question_echo(
        &self,
        chat: &mut Session,
        delivery: Uuid,
        id: &str,
        answers: BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        let found: Option<String> = self.db.query_row(
            "SELECT v.run_id FROM runs r JOIN view_runs v ON r.id=v.run_id,
                json_each(v.payload,'$.interactions') i
             WHERE r.session_id=?1 AND i.value ->> '$.value.id'=?2
                AND json_type(i.value,'$.value.followup')='object' AND i.value ->> '$.value.state'='Pending'
             ORDER BY r.rowid DESC LIMIT 1", params![chat.id.to_string(),id], |row| row.get(0)).optional()?;
        let Some(found) = found else { return Ok(()) };
        let origin = found.parse()?;
        let request = self.followup_request(chat.id, origin, id)?;
        let response = InteractionResponse::Answers(answers);
        if request.value.validate_response(&response).is_err() {
            return Ok(());
        }
        let Some(receipt) = request.value.recordable_reply(&response) else {
            return Ok(());
        };
        self.record_question_answer(chat.id, origin, &request.scope, id, receipt)?;

        // The user's echoed item acknowledges a delivery, including one sent by
        // another client. A later steer acknowledgement must not send it again.
        let queued = chat
            .queue
            .iter()
            .find(|q| {
                q.question_reply
                    .as_ref()
                    .is_some_and(|r| r.run_id == origin && r.request_id == id)
            })
            .map(|q| q.id);
        let key = if let Some(key) = queued {
            Self::take_queued(chat, key)?;
            key
        } else {
            Uuid::new_v4()
        };
        if let (InteractionBody::Questions(qs), InteractionResponse::Answers(answers)) =
            (&request.value.body, response)
        {
            let model = self.db.query_row(
                "SELECT model FROM runs WHERE id=?",
                [delivery.to_string()],
                |r| r.get(0),
            )?;
            let message = Message {
                id: key,
                session_id: chat.id,
                run_id: delivery,
                sequence: 0,
                role: Role::User,
                kind: ContentKind::Text,
                content: answer_summary(qs, &answers),
                name: None,
                harness: HarnessId::Codex,
                model,
                state: RunState::Completed,
                attachments: vec![],
            };
            self.insert_message(&message, &format!("question-answer:{key}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{CodexParser, model::AnswerRecord, protocol::ProtocolEvent};
    use serde_json::{Value, json};

    fn frame(item: Value, thread: &str) -> Value {
        json!({"method":"item/completed","params":{"threadId":thread,"turnId":"t","item":item}})
    }
    fn ask() -> Value {
        frame(
            json!({"id":"one","type":"agentMessage","delivery":"async","questions":[{"title":"Use which build?","options":["Debug","Release"]}]}),
            "root",
        )
    }
    fn echo(thread: &str, index: usize) -> Value {
        let key = json!(["request_user_input_async", "one", index]).to_string();
        let body = json!([{"questionItemId":key,"question":"Use which build?","answer":"Debug"}]);
        frame(
            json!({"id":"echo","type":"userMessage","content":[{"type":"text","text":format!("<send_user_message_question_reply>\n{body}\n</send_user_message_question_reply>")}]}),
            thread,
        )
    }
    fn finished(repo: &Repository, run: Uuid, state: RunState) -> Result<()> {
        repo.apply(run, &AgentEvent::Finished { state, error: None })
    }
    fn chat(repo: &Repository) -> Result<(Uuid, Uuid)> {
        let project = repo.add_project(std::env::temp_dir())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "original")?.run_id;
        repo.apply(run, &AgentEvent::SessionReady("root".into()))?;
        Ok((chat, run))
    }

    #[test]
    fn old_async_messages_and_later_external_answers_backfill_once_in_order() -> Result<()> {
        let repo = Repository::memory()?;
        let (chat, first) = chat(&repo)?;
        let mut parser = CodexParser::default();
        for event in parser.parse(&ask()) {
            if !matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)))
            {
                repo.apply(first, &event)?;
            }
        }
        finished(&repo, first, RunState::Completed)?;
        let later = repo.prepare(chat, "followup")?.run_id;
        repo.apply(
            later,
            &AgentEvent::Protocol(ProtocolEvent::codex(&echo("root", 0))),
        )?;
        finished(&repo, later, RunState::Completed)?;
        let before = repo.session_view(chat)?;
        assert!(before.runs[0].view.interactions.is_empty());
        repo.restore_followup_questions()?;
        let after = repo.session_view(chat)?;
        let expected = InteractionReply::Answers(BTreeMap::from([(
            "0".to_owned(),
            AnswerRecord::Visible(vec!["Debug".into()]),
        )]));
        assert_eq!(after.runs[0].view.interactions.len(), 1);
        let card = &after.runs[0].view.interactions[0].value;
        assert_eq!(card.state, InteractionState::Resolved);
        assert_eq!(card.reply.as_ref(), Some(&expected));
        assert_eq!(after.runs[0].view.state, Some(RunState::Completed));
        let mut replay = before;
        for event in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&event)?;
        }
        assert_eq!(after, replay);
        repo.restore_followup_questions()?;
        assert_eq!(repo.session_view(chat)?, after);
        Ok(())
    }

    #[test]
    fn only_an_echo_on_the_owning_thread_settles_and_dequeues_an_answer() -> Result<()> {
        let repo = Repository::memory()?;
        let (chat, origin) = chat(&repo)?;
        for event in CodexParser::default().parse(&ask()) {
            repo.apply(origin, &event)?;
        }
        finished(&repo, origin, RunState::Completed)?;
        let id = repo.session_view(chat)?.runs[0].view.interactions[0]
            .value
            .id
            .clone();
        let item = repo
            .queue_question_answer(
                chat,
                origin,
                &id,
                BTreeMap::from([("0".into(), vec!["Release".into()])]),
            )?
            .unwrap();
        let another = repo.prepare_background(chat, "another turn")?.run_id;
        for event in [echo("foreign", 0), echo("root", 99)] {
            repo.apply(another, &AgentEvent::Protocol(ProtocolEvent::codex(&event)))?;
            assert_eq!(repo.session(chat)?.queue[0].id, item);
            assert!(
                repo.session_view(chat)?.runs[0].view.interactions[0]
                    .value
                    .reply
                    .is_none()
            );
        }
        for _ in 0..2 {
            repo.apply(
                another,
                &AgentEvent::Protocol(ProtocolEvent::codex(&echo("root", 0))),
            )?;
        }
        assert!(repo.session(chat)?.queue.is_empty());
        assert!(repo.queued_input(chat, item).is_err());
        assert_eq!(
            repo.messages(chat)?
                .iter()
                .filter(|m| m.content == "Use which build?\nDebug")
                .count(),
            1
        );
        assert_eq!(
            repo.session_view(chat)?.runs[0].view.interactions[0]
                .value
                .state,
            InteractionState::Resolved
        );
        Ok(())
    }

    #[test]
    fn failed_delivery_retries_in_its_thread_and_a_fork_cannot_send_to_its_parent() -> Result<()> {
        let repo = Repository::memory()?;
        let (chat, run) = chat(&repo)?;
        for event in CodexParser::default().parse(&ask()) {
            repo.apply(run, &event)?;
        }
        finished(&repo, run, RunState::Completed)?;
        let id = repo.session_view(chat)?.runs[0].view.interactions[0]
            .value
            .id
            .clone();
        let answers = BTreeMap::from([("0".into(), vec!["Release".into()])]);
        let fork = repo.fork_session_through(chat, run)?;
        let fork_run = repo.session_view(fork)?.runs[0].run_id;
        assert!(
            repo.queue_question_answer(fork, fork_run, &id, answers.clone())
                .is_err()
        );
        let item = repo
            .queue_question_answer(chat, run, &id, answers)?
            .unwrap();
        let delivery = repo.prepare_queued(chat, item)?;
        finished(&repo, delivery.run_id, RunState::Failed)?;
        let retry = repo.prepare_retry(chat, delivery.run_id)?;
        assert_eq!(retry.request.session_id.as_deref(), Some("root"));
        assert_eq!(retry.request.prompt, delivery.request.prompt);
        assert_eq!(
            repo.messages(chat)?
                .iter()
                .filter(|m| m.content == "Use which build?\nRelease")
                .count(),
            1
        );
        Ok(())
    }
}
