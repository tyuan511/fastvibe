//! Durations observed while a pane watches a chat. Loading history never starts a stopwatch.
use fastvibe_core::{
    harness::{
        ToolStatus,
        model::{InteractionBody, Scoped, ToolView},
    },
    repository::RunView,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Working,
    Ended,
}

#[derive(Default)]
struct Clock {
    phase: Option<Phase>,
    missed_start: bool,
    // Approvals can separate stretches of actual execution.
    spans: Vec<(Instant, Option<Instant>)>,
}

impl Clock {
    fn observe(&mut self, phase: Phase, now: Instant, loading: bool) {
        if self.phase == Some(phase) {
            return;
        }
        if let Some((_, end @ None)) = self.spans.last_mut() {
            *end = Some(now);
        }
        if self.phase == Some(Phase::Ended) {
            self.spans.clear();
            self.missed_start = false;
        }
        self.missed_start |= phase == Phase::Working && loading;
        if phase == Phase::Working && !self.missed_start {
            self.spans.push((now, None));
        }
        self.phase = Some(phase);
    }

    fn duration(&self, now: Instant) -> Option<Duration> {
        if self.missed_start || self.spans.is_empty() || self.phase == Some(Phase::Waiting) {
            return None;
        }
        Some(
            self.spans
                .iter()
                .map(|&(start, end)| end.unwrap_or(now).saturating_duration_since(start))
                .sum(),
        )
    }
}

fn waiting_on(tool: &Scoped<ToolView>, run: &RunView) -> bool {
    run.view.interactions.iter().any(|r| {
        if !r.value.waits_for_user() {
            return false;
        }
        match &r.value.body {
            InteractionBody::Permission {
                call: Some(call), ..
            } => call.matches(&tool.scope, &tool.value),
            InteractionBody::Permission { call: None, .. } => {
                r.scope.item_id.as_deref() == Some(tool.value.id.as_str())
                    && (r.scope.same_owner(&tool.scope)
                        || r.scope.is_root(run.view.remote_session_id.as_deref())
                            && tool.scope.is_root(run.view.remote_session_id.as_deref()))
            }
            _ => false,
        }
    })
}

#[derive(Default)]
pub(super) struct ToolTimes(HashMap<Uuid, Vec<Clock>>);

impl ToolTimes {
    pub(super) fn observe(&mut self, run: &RunView, now: Instant, loading: bool) {
        if run.view.tools.is_empty() || loading && run.view.state.is_some_and(|s| s.is_terminal()) {
            return;
        }
        let clocks = self.0.entry(run.run_id).or_default();
        clocks.resize_with(run.view.tools.len(), Clock::default);
        for (clock, tool) in clocks.iter_mut().zip(&run.view.tools) {
            let phase = match tool.value.display_status() {
                ToolStatus::Pending | ToolStatus::Running if waiting_on(tool, run) => {
                    Phase::Waiting
                }
                ToolStatus::Pending | ToolStatus::Running => Phase::Working,
                _ => Phase::Ended,
            };
            clock.observe(phase, now, loading);
        }
    }

    pub(super) fn elapsed(&self, run: Uuid, index: usize, now: Instant) -> Option<u64> {
        let clock = self.0.get(&run)?.get(index)?;
        Some(clock.duration(now)?.as_millis() as u64)
    }

    /// Elapsed wall time while any of the group's tools was executing. Parallel calls
    /// overlap in the live clock; completed groups show the sum of their individual times.
    pub(super) fn live_group(
        &self,
        run: Uuid,
        indices: impl Iterator<Item = usize>,
        now: Instant,
    ) -> Option<u64> {
        let clocks = self.0.get(&run)?;
        let mut spans = Vec::new();
        let mut running = false;
        for i in indices {
            let clock = clocks.get(i)?;
            if clock.missed_start || clock.spans.is_empty() || clock.phase == Some(Phase::Waiting) {
                return None;
            }
            for &(start, end) in &clock.spans {
                running |= end.is_none();
                spans.push((start, end.unwrap_or(now)));
            }
        }
        if !running {
            return None;
        }
        spans.sort_unstable();
        let mut through = spans[0].0;
        let mut duration = Duration::ZERO;
        for (start, end) in spans {
            duration += end.saturating_duration_since(through.max(start));
            through = through.max(end);
        }
        Some(duration.as_millis() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastvibe_core::harness::{
        HarnessId,
        model::{ApprovalCall, Interaction, InteractionState, Scope, ViewState},
    };

    #[test]
    fn overlapping_tools_exclude_approval_waits_and_keep_scope() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let scope = |session: &str| Scope {
            session_id: Some(session.to_owned()),
            ..Default::default()
        };
        let id = Uuid::new_v4();
        let mut run = RunView {
            directory: None,
            requested_model: "default".into(),
            run_id: id,
            harness: HarnessId::Codex,
            started_ms: None,
            finished_ms: None,
            assistant_ms: None,
            view: ViewState::default(),
        };
        for session in ["root", "worker"] {
            let mut t = ToolView::new("same".into());
            t.status = ToolStatus::Running;
            run.view.tools.push(Scoped {
                scope: scope(session),
                value: t,
            });
        }
        let request = Interaction {
            id: "approval".into(),
            title: String::new(),
            state: InteractionState::Pending,
            followup: None,
            reply: None,
            body: InteractionBody::Permission {
                tool: None,
                input: None,
                description: None,
                choices: vec![],
                files: vec![],
                call: Some(Box::new(ApprovalCall {
                    item_id: "same".into(),
                    session_id: "root".into(),
                    turn_id: None,
                })),
            },
        };
        let mut timer = ToolTimes::default();
        timer.observe(&run, at(0), false);
        run.view.interactions.push(Scoped {
            scope: scope("root"),
            value: request,
        });
        timer.observe(&run, at(300), false);
        assert_eq!(timer.elapsed(id, 0, at(900)), None);
        assert_eq!(timer.elapsed(id, 1, at(900)), Some(900));
        run.view.interactions[0].value.state = InteractionState::Resolved;
        timer.observe(&run, at(900), false);
        timer.observe(&run, at(950), false);
        assert_eq!(
            timer.live_group(id, [0, 1].into_iter(), at(1000)),
            Some(1000)
        );
        assert_eq!(timer.live_group(id, [0, 5].into_iter(), at(1000)), None);
        for t in &mut run.view.tools {
            t.value.status = ToolStatus::Completed;
        }
        timer.observe(&run, at(1000), false);
        assert_eq!(timer.elapsed(id, 0, at(2000)), Some(400));
        assert_eq!(timer.elapsed(id, 1, at(2000)), Some(1000));
        assert_eq!(timer.live_group(id, [0, 1].into_iter(), at(2000)), None);
    }

    #[test]
    fn opening_mid_call_never_invents_a_time_and_a_retry_starts_fresh() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut clock = Clock::default();
        clock.observe(Phase::Working, at(0), true);
        clock.observe(Phase::Waiting, at(50), false);
        clock.observe(Phase::Working, at(80), false);
        clock.observe(Phase::Ended, at(100), false);
        assert_eq!(clock.duration(at(120)), None);
        clock.observe(Phase::Working, at(200), false);
        assert_eq!(clock.duration(at(225)), Some(Duration::from_millis(25)));
    }
}
