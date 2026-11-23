use super::*;
use crate::harness::{
    ConfigValue,
    model::{Change, Interaction, InteractionState, NormalizedEvent, Scoped, ViewState},
};

impl Repository {
    /// A completed planning turn can be settled after the driver has exited.
    /// When the decision starts a turn, its receipt and new run commit together.
    pub fn answer_plan_review(
        &self,
        session: Uuid,
        run: Uuid,
        request: &str,
        response: &InteractionResponse,
    ) -> Result<Option<PreparedRun>> {
        if Self::plan_response_prompt(response).is_some() {
            self.pending_plan_review(&self.session(session)?, run, request, response)?;
            return self
                .prepare_checked(
                    session,
                    RunInput::PlanResponse {
                        origin: run,
                        request,
                        response,
                    },
                    None,
                )
                .map(Some);
        }
        let tx = self.immediate()?;
        self.settle_plan_review(&self.session(session)?, run, request, response)?;
        tx.commit()?;
        Ok(None)
    }

    pub(super) fn plan_response_prompt(response: &InteractionResponse) -> Option<(&str, bool)> {
        match response {
            InteractionResponse::Choice(id) if id == "approve" => {
                Some(("Implement the plan.", true))
            }
            InteractionResponse::RevisePlan { note } => Some((note.trim(), false)),
            _ => None,
        }
    }

    fn pending_plan_review(
        &self,
        session: &Session,
        run: Uuid,
        id: &str,
        response: &InteractionResponse,
    ) -> Result<Scoped<Interaction>> {
        self.require_latest(session.id, run, "completed")?;
        let project = self.chat_project(Some(session.project_id))?;
        ensure!(!session.archived && !project.archived, "请先恢复会话和项目");
        ensure!(!session.state.is_active(), "会话仍在运行");
        let review = self
            .followup_request(session.id, run, id)
            .context("找不到待审批的计划")?;
        ensure!(
            review.value.is_detached_plan_review(),
            "此请求不接受计划审批"
        );
        ensure!(
            review.value.followup.as_ref().is_some_and(|target| {
                session.binding.as_ref() == Some(&target.binding)
                    && session.harness == target.binding.harness
            }) && session.config.get("plan_mode") == Some(&ConfigValue::Bool(true))
                && self.run_directory(run)?.as_deref() == Some(session.working_directory.as_path()),
            "此计划所属的会话已更改"
        );
        review.value.validate_response(response)?;
        Ok(review)
    }

    pub(super) fn settle_plan_review(
        &self,
        session: &Session,
        run: Uuid,
        id: &str,
        response: &InteractionResponse,
    ) -> Result<()> {
        let review = self.pending_plan_review(session, run, id, response)?;
        let reply = review
            .value
            .recordable_reply(response)
            .context("计划审批决定无效")?;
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
                session.id,
                &NormalizedEvent {
                    scope: review.scope.clone(),
                    change,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn withdraw_plan_reviews(&self, session: Uuid, run: Uuid) -> Result<()> {
        let payload: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM view_runs
             WHERE run_id=? AND EXISTS (
                SELECT 1 FROM json_each(payload,'$.interactions') AS item
                WHERE item.value ->> '$.value.state' = 'Pending'
                    AND item.value ->> '$.value.followup.item_id' IS NOT NULL
             )",
                [run.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(payload) = payload else {
            return Ok(());
        };
        let view: ViewState = serde_json::from_str(&payload)?;
        for item in view.interactions.into_iter().filter(|item| {
            item.value.state == InteractionState::Pending && item.value.is_detached_plan_review()
        }) {
            self.record_view(
                run,
                session,
                &NormalizedEvent {
                    scope: item.scope,
                    change: Change::InteractionResolved {
                        id: item.value.id,
                        state: InteractionState::Cancelled,
                    },
                },
            )?;
        }
        Ok(())
    }
}
