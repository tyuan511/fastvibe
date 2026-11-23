use super::*;
use crate::presentation::{ContextReading, bound_context};
use fastvibe_core::{
    harness::context::{ContextReport, ContextResult, ContextSource},
    repository::{ContextKey, ContextSnapshot},
};
use std::time::Duration;

pub const CONTEXT_REFRESH_MS: u64 = 2_000;

#[derive(Default)]
pub(super) struct LiveContext {
    next: Option<Instant>,
    pending: bool,
    failures: u32,
    error: Option<String>,
}

impl LiveContext {
    fn due(&self, now: Instant) -> bool {
        !self.pending && self.next.is_none_or(|next| now >= next)
    }

    fn finish(&mut self, now: Instant, error: Option<String>) {
        self.pending = false;
        self.failures = if error.is_some() {
            (self.failures + 1).min(3)
        } else {
            0
        };
        self.next = Some(now + Duration::from_millis(CONTEXT_REFRESH_MS << self.failures));
        self.error = error;
    }
}

pub struct LiveContextRead {
    pub key: ContextKey,
    pub sequence: i64,
    pub requested_ms: u64,
    pub result: Result<ContextResult, String>,
}

fn request_context<'a>(session: &Session, view: &'a SessionView) -> Option<ContextReading<'a>> {
    let last = view.runs.last()?;
    let binding = session
        .binding
        .as_ref()
        .filter(|b| b.harness == session.harness)
        .map(|b| b.remote_id.as_str());
    if view.cursor.session_id != session.id
        || last.harness != session.harness
        || last
            .directory
            .as_ref()
            .is_some_and(|cwd| cwd != &session.working_directory)
        || (!last.requested_model.is_empty() && last.requested_model != session.model)
        || last
            .view
            .remote_session_id
            .as_deref()
            .is_some_and(|id| Some(id) != binding)
    {
        return None;
    }
    bound_context(view, session.harness, binding)
}

impl Controller {
    /// An explicit account read replaces previous windows; later live updates replace
    /// only the windows they report, even when the numeric value repeats an older event.
    pub fn account_limits<'a>(
        &'a self,
        harness: HarnessId,
        read: Option<(i64, &'a fastvibe_core::harness::limits::LimitReport)>,
        now_ms: u64,
    ) -> Vec<&'a fastvibe_core::harness::model::RateLimit> {
        let Some((cursor, report)) = read else {
            return self
                .view
                .as_ref()
                .map(|v| crate::presentation::reported_limits(v, harness, now_ms))
                .unwrap_or_default();
        };
        let mut windows: Vec<_> = report.windows.iter().collect();
        let mut updates = Vec::new();
        if let Some(view) = &self.view {
            for run in view.runs.iter().filter(|r| r.harness == harness) {
                if let Some(turn) = self.turn_index.get(&run.run_id) {
                    for (&i, &seq) in &turn.limits {
                        if seq > cursor
                            && let Some(limit) = run.view.rate_limits.get(i)
                            && limit.scope.is_root(run.view.remote_session_id.as_deref())
                        {
                            updates.push((seq, i, &limit.value));
                        }
                    }
                }
            }
        }
        updates.sort_unstable_by_key(|&(seq, i, _)| (seq, i));
        for (_, _, newer) in updates {
            if let Some(old) = windows.iter_mut().find(|w| w.id == newer.id) {
                *old = newer;
            } else {
                windows.push(newer);
            }
        }
        windows.retain(|r| r.resets_at.is_none_or(|t| t > now_ms as f64 / 1000.));
        windows
    }

    fn request_context(&self) -> Option<ContextReading<'_>> {
        request_context(self.active()?, self.view.as_ref()?)
    }

    pub fn context_key(&self) -> Option<ContextKey> {
        let session = self.active()?;
        let view = self.view.as_ref()?;
        let run = view.runs.last()?;
        if view.cursor.session_id != session.id
            || run.harness != session.harness
            || !self
                .registry
                .get(session.harness)?
                .supports_context_report()
        {
            return None;
        }
        let source = ContextSource::of(session)?;
        let usage = self.request_context().unwrap_or_default().usage;
        Some(ContextKey {
            source,
            run: run.run_id,
            request_tokens: usage.used,
            request_window: usage.window,
            live: session.state.is_active(),
        })
    }

    pub fn tray_context(&self) -> ContextReading<'_> {
        let mut reading = self.request_context().unwrap_or_default();
        if let Some(saved) = self.measured_context() {
            let reported_model = saved.report.model.as_deref();
            if self
                .context_key()
                .is_some_and(|key| key.same_request(&saved.key))
                && reading
                    .model
                    .zip(reported_model)
                    .is_none_or(|(a, b)| a == b)
            {
                if reading.usage.used.unwrap_or(0) == 0 {
                    reading.usage.used = Some(saved.report.used);
                    reading.usage.window = Some(saved.report.window);
                } else {
                    reading.usage.window = reading.usage.window.or(Some(saved.report.window));
                }
                reading.model = reading.model.or(reported_model);
            } else if reading.usage.used.is_some()
                && reading.model.is_some()
                && reading.model == reported_model
            {
                // The request changed the occupied tokens. Its model and native session
                // still match the capacity measured by this report.
                reading.usage.window = reading.usage.window.or(Some(saved.report.window));
            }
        }
        reading
    }

    pub fn read_context(&self, key: &ContextKey) -> Result<ContextResult> {
        ensure!(self.context_key().as_ref() == Some(key), "会话已更改");
        let driver = self
            .registry
            .get(key.source.binding.harness)
            .context("助手不可用")?;
        let runs = self.running();
        let live = if key.live {
            Some(&runs.get(&key.run).context("会话正在连接，请稍后重试")?.run)
        } else {
            None
        };
        driver.read_context(key.source.clone(), live)
    }

    /// Live reads belong to the running turn. The window can call this even
    /// while another pane owns the visible composer for that turn.
    pub fn due_live_context_reads(&self, now: Instant, requested_ms: u64) -> Vec<LiveContextRead> {
        let eligible: Vec<_> = self
            .running()
            .iter()
            .filter_map(|(id, run)| {
                (!run.stopping
                    && self.is_session_shown(run.session_id)
                    && run.context.as_ref().is_some_and(|state| state.due(now)))
                .then_some((*id, run.session_id))
            })
            .collect();
        eligible
            .into_iter()
            .filter_map(|(run, session)| {
                self.begin_live_context(run, session, requested_ms)
                    .ok()
                    .flatten()
            })
            .collect()
    }

    fn begin_live_context(
        &self,
        run: Uuid,
        session: Uuid,
        requested_ms: u64,
    ) -> Result<Option<LiveContextRead>> {
        let chat = self.repo.session(session)?;
        let Some(source) = ContextSource::of(&chat) else {
            return Ok(None);
        };
        let loaded;
        let view = if let Some(view) = self
            .view
            .as_ref()
            .filter(|v| v.cursor.session_id == session)
        {
            view
        } else {
            loaded = self.repo.session_view(session)?;
            &loaded
        };
        // A resumed turn has a saved binding before its transport is ready.
        if !view.runs.last().is_some_and(|r| {
            r.run_id == run
                && r.view.remote_session_id.as_deref() == Some(source.binding.remote_id.as_str())
        }) {
            return Ok(None);
        }
        let usage = request_context(&chat, view).unwrap_or_default().usage;
        let key = ContextKey {
            source,
            run,
            request_tokens: usage.used,
            request_window: usage.window,
            live: true,
        };
        let mut runs = self.shared.running.borrow_mut();
        let running = &mut runs.get_mut(&run).context("会话已结束")?;
        let state = running
            .context
            .as_mut()
            .context("当前助手未提供上下文分类")?;
        let driver = self.registry.get(chat.harness).context("助手不可用")?;
        state.pending = true;
        let result = driver
            .read_context(key.source.clone(), Some(&running.run))
            .map_err(|e| e.to_string());
        Ok(Some(LiveContextRead {
            key,
            sequence: view.cursor.sequence,
            requested_ms,
            result,
        }))
    }

    pub fn finish_live_context(
        &mut self,
        key: ContextKey,
        sequence: i64,
        requested_ms: u64,
        result: Result<ContextReport, String>,
        now: Instant,
    ) {
        let run = key.run;
        let error = result
            .and_then(|report| {
                self.store_context(ContextSnapshot {
                    key,
                    sequence,
                    requested_ms,
                    report,
                })
                .map_err(|e| e.to_string())
            })
            .err();
        if let Some(state) = self
            .shared
            .running
            .borrow_mut()
            .get_mut(&run)
            .and_then(|r| r.context.as_mut())
        {
            state.finish(now, error);
        }
    }

    pub fn live_context_status(&self) -> (bool, Option<String>) {
        self.active_run()
            .and_then(|(_, run)| {
                run.context
                    .as_ref()
                    .map(|state| (state.pending, state.error.clone()))
            })
            .unwrap_or_default()
    }

    pub fn retry_live_context(&self) -> bool {
        let Some(session) = self.snapshot.active_session else {
            return false;
        };
        let mut runs = self.shared.running.borrow_mut();
        let Some(state) = runs
            .values_mut()
            .find(|run| run.session_id == session && !run.stopping)
            .and_then(|run| run.context.as_mut())
        else {
            return false;
        };
        state.next = None;
        true
    }

    pub fn reload_context_snapshot(&mut self) -> Result<()> {
        self.context_snapshot = self
            .snapshot
            .active_session
            .map(|id| self.repo.context_snapshot(id))
            .transpose()?
            .flatten();
        Ok(())
    }

    pub fn measured_context(&self) -> Option<&ContextSnapshot> {
        let saved = self.context_snapshot.as_ref()?;
        let session = self.active()?;
        (session.id == saved.key.source.session
            && session.harness == saved.key.source.binding.harness
            && session.binding.as_ref() == Some(&saved.key.source.binding)
            && session.model == saved.key.source.model
            && session.working_directory == saved.key.source.directory)
            .then_some(saved)
    }

    pub fn store_context(&mut self, snapshot: ContextSnapshot) -> Result<()> {
        let session = snapshot.key.source.session;
        let stored = self.repo.save_context_snapshot(&snapshot)?;
        if self.snapshot.active_session == Some(session) {
            self.context_snapshot = if stored {
                Some(snapshot)
            } else {
                self.repo.context_snapshot(session)?
            };
        }
        Ok(())
    }
}
