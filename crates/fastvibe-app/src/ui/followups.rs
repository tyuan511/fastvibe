//! Actions for deliveries tied to a particular chat and turn.
use super::*;

impl App {
    pub(super) fn draft_placeholder(&self) -> SharedString {
        if self
            .controller
            .active()
            .is_some_and(|s| s.state.is_active())
        {
            if self
                .controller
                .active()
                .is_some_and(|s| s.state == fastvibe_core::harness::RunState::Waiting)
            {
                "回复上方请求，或添加后续消息…".into()
            } else if self.can_steer() {
                format!(
                    "添加后续消息，{} 立即跟进…",
                    self.controller.send_key().steer_shortcut()
                )
                .into()
            } else {
                "添加到消息队列…".into()
            }
        } else if self.controller.timeline.is_empty() {
            "描述你想完成的任务…".into()
        } else {
            "输入消息…".into()
        }
    }

    pub(super) fn update_draft_placeholder(&self, w: &mut Window, cx: &mut Context<Self>) {
        let hint = self.draft_placeholder();
        self.draft
            .update(cx, |d, cx| d.set_placeholder(hint, w, cx));
    }

    pub(super) fn can_steer(&self) -> bool {
        self.controller.can_steer()
    }
    pub(super) fn steer_pending(&self, item: Uuid) -> bool {
        self.controller.steer_pending(item)
    }

    pub(super) fn queue_current(
        &mut self,
        prompt: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Uuid> {
        if self.submit_btw(prompt, w, cx) {
            return None;
        }
        let session = self.controller.snapshot.active_session?;
        match self.controller.repo.queue_draft(session, prompt) {
            Ok(id) => {
                self.reload_pane(w, cx);
                self.bind_draft(w, cx);
                self.draft.update(cx, |d, cx| d.focus(w, cx));
                self.catalog_changed(w, cx);
                Some(id)
            }
            Err(e) => {
                self.report(e, w, cx);
                None
            }
        }
    }

    pub(super) fn steer_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.draft.read(cx).value().to_string();
        if self.can_steer()
            && !self.imports_pending()
            && !self.switch_in_progress_here()
            && (!prompt.trim().is_empty() || self.has_draft_attachments())
            && let Some(item) = self.queue_current(&prompt, w, cx)
        {
            self.send_queued_now(item, w, cx);
        }
    }

    pub(super) fn send_queued_now(&mut self, item: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        let running = self.controller.active_run().map(|(id, _)| id);
        if let Some(run) = running {
            if let Err(e) = self.controller.send_queued_now(run, item) {
                self.report(e, w, cx);
            }
            self.reload_pane(w, cx);
            self.catalog_changed(w, cx);
        } else {
            match self.controller.start_queued(session, item) {
                Ok((run, rx)) => self.watch_run(run, rx, w, cx),
                Err(e) => self.report(e, w, cx),
            }
        }
    }

    pub(super) fn edit_queued(&mut self, item: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if self.steer_pending(item) {
            return;
        }
        let Some(session) = self.controller.active() else {
            return;
        };
        let Some(entry) = session.queue.iter().find(|i| i.id == item) else {
            return;
        };
        if let Some(reply) = entry.question_reply.clone() {
            self.edit_question_answer(session.id, item, &reply, w, cx);
            return;
        }
        let input = self.draft.read(cx);
        let range = input.selected_range();
        let mut text = input.value().to_string();
        let caret = range.start + entry.prompt.len();
        text.replace_range(range, &entry.prompt);
        match self
            .controller
            .repo
            .edit_queued(session.id, item, text.clone())
        {
            Ok(()) => {
                self.input_history = None;
                self.reload_pane(w, cx);
                let restored = self.restored_input(text.clone());
                self.draft.update(cx, |input, cx| {
                    if input.content() != restored {
                        input.set_value(restored, w, cx);
                    }
                    input.set_selected_range(caret..caret, cx);
                    input.focus(w, cx);
                });
                self.catalog_changed(w, cx);
            }
            Err(e) => self.report(e, w, cx),
        }
    }

    pub(super) fn remove_queued(&mut self, item: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        if self.steer_pending(item) {
            return;
        }
        match self.controller.repo.remove_queued(session, item) {
            Ok(()) => {
                self.reload_pane(w, cx);
                self.catalog_changed(w, cx);
            }
            Err(e) => self.report(e, w, cx),
        }
    }

    pub(super) fn resume_queue(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        if let Err(e) = self.controller.repo.pause_queue(session, false) {
            self.report(e, w, cx);
            return;
        }
        self.advance_queue(session, w, cx);
        self.reload_pane(w, cx);
        self.catalog_changed(w, cx);
    }

    pub(super) fn advance_queue(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let result = self.controller.next_queued(session).and_then(|item| {
            item.map(|id| self.controller.start_queued(session, id))
                .transpose()
        });
        match result {
            Ok(Some((run, rx))) => self.watch_run(run, rx, w, cx),
            Ok(None) => {}
            Err(e) => {
                if let Err(err) = self.controller.repo.pause_queue(session, true) {
                    self.report(err, w, cx);
                }
                self.report(e, w, cx);
                self.reload_pane(w, cx);
            }
        }
    }

    pub(super) fn retry_failed_turn(&mut self, run: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        self.retry_session_turn(session, run, w, cx);
    }

    pub(super) fn retry_session_turn(
        &mut self,
        session: Uuid,
        run: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.controller.retry_failed(session, run) {
            Ok((run, rx)) => self.watch_run(run, rx, w, cx),
            Err(e) => self.report(e, w, cx),
        }
    }
    pub(super) fn resume_interrupted_turn(
        &mut self,
        run: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        match self.controller.resume_interrupted(session, run) {
            Ok((run, rx)) => self.watch_run(run, rx, w, cx),
            Err(e) => self.report(e, w, cx),
        }
    }
}
