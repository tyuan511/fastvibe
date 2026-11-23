//! Checklist progress belongs in the header. A proposed plan is a transcript entry.
use super::*;
use fastvibe_core::harness::approval::ApprovalMode;

#[derive(Debug, Clone, Copy)]
pub struct PlanSummary<'a> {
    pub plan: &'a PlanView,
    pub completed: usize,
    pub total: usize,
    pub step: usize,
    pub active_step: Option<&'a str>,
    pub own_turn: Option<RunState>,
}
impl PlanSummary<'_> {
    pub fn visible_in_header(self) -> bool {
        self.completed < self.total || self.own_turn.is_some_and(RunState::is_active)
    }
}

/// A cleared checklist replaces the previous one. A proposal or another
/// agent's work leaves the session's own checklist alone.
pub fn active_plan_summary(view: &SessionView) -> Option<PlanSummary<'_>> {
    let (run, plan) = view
        .runs
        .iter()
        .rev()
        .find_map(|run| run.view.latest_checklist().map(|plan| (run, plan)))?;
    let total = plan.entries.len();
    if total == 0 {
        return None;
    }
    let status = |step: &fastvibe_core::harness::PlanEntry| PlanStepStatus::from_wire(&step.status);
    let completed = plan
        .entries
        .iter()
        .filter(|s| status(s) == PlanStepStatus::Done)
        .count();
    let current = plan
        .entries
        .iter()
        .position(|s| status(s) == PlanStepStatus::Active)
        .or_else(|| {
            plan.entries
                .iter()
                .position(|s| status(s) == PlanStepStatus::Pending)
        });
    Some(PlanSummary {
        plan,
        completed,
        total,
        step: current.map_or(total, |index| index + 1),
        active_step: current.map(|i| plan.entries[i].content.as_str()),
        own_turn: view
            .runs
            .last()
            .filter(|r| r.run_id == run.run_id)
            .and_then(|r| r.view.state),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalSource {
    Plan(usize),
    Tool(usize),
}

impl ProposalSource {
    pub fn body(self, view: &ViewState) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Plan(index) => {
                let plan = &view.plans[index].value;
                match (
                    plan.text.trim().is_empty(),
                    plan.explanation.as_deref().filter(|s| !s.trim().is_empty()),
                ) {
                    (true, Some(explanation)) => explanation.into(),
                    (false, Some(explanation)) => format!("{}\n\n{explanation}", plan.text).into(),
                    (_, None) => plan.text.as_str().into(),
                }
            }
            Self::Tool(index) => {
                let tool = &view.tools[index].value;
                submitted_plan(Some(&tool.name), tool.input.as_ref())
                    .unwrap_or_default()
                    .into()
            }
        }
    }
}

pub(super) fn submitted_plan<'a>(tool: Option<&str>, input: Option<&'a Value>) -> Option<&'a str> {
    fastvibe_core::harness::approval_plan_markdown(tool, input)
}

#[derive(Debug, PartialEq, Eq)]
pub enum PlanDecision<'a> {
    Approved(Option<ApprovalMode>),
    Continue(Option<&'a str>),
    Dismissed,
    Recorded,
}

impl<'a> PlanDecision<'a> {
    pub fn of(request: &'a Interaction) -> Self {
        match (&request.state, &request.reply) {
            (InteractionState::Cancelled | InteractionState::Interrupted, _)
            | (_, Some(InteractionReply::Cancel)) => Self::Dismissed,
            (_, Some(InteractionReply::Choice(id))) if id == "cancel" => Self::Dismissed,
            (_, Some(InteractionReply::Choice(id)))
                if ApprovalMode::from_build_choice(id).is_some() || id == "approve_session" =>
            {
                Self::Approved(
                    request
                        .plan_build_choices()
                        .find_map(|(mode, choice)| (choice.id == *id).then_some(mode)),
                )
            }
            (_, Some(InteractionReply::Choice(id))) if id == "deny" => Self::Continue(None),
            (_, Some(InteractionReply::RevisePlan { note })) => Self::Continue(Some(note)),
            _ => Self::Recorded,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanRevision<'a> {
    pub number: usize,
    pub previous: Option<&'a str>,
}

impl Default for PlanRevision<'_> {
    fn default() -> Self {
        Self {
            number: 1,
            previous: None,
        }
    }
}

impl PlanRevision<'_> {
    pub fn title(self) -> String {
        if self.number > 1 {
            format!("计划 {}", self.number)
        } else {
            "计划".into()
        }
    }
}

/// Use recorded approvals in display order. Only consecutive proposals from
/// this planner belong to the revision chain, even when the turn changes.
pub fn plan_revision<'a>(
    session: &'a SessionView,
    run_id: Uuid,
    request: &str,
) -> PlanRevision<'a> {
    let Some(at) = session.runs.iter().position(|run| run.run_id == run_id) else {
        return PlanRevision::default();
    };
    let current = &session.runs[at].view;
    let Some((index, plan)) = current
        .interactions
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.value.id == request && entry.value.plan_markdown().is_some())
    else {
        return PlanRevision::default();
    };
    let root = plan.scope.is_root(current.remote_session_id.as_deref());
    let mut revision = PlanRevision::default();
    for (run_index, run) in session.runs[..=at].iter().enumerate().rev() {
        let end = if run_index == at {
            index
        } else {
            run.view.interactions.len()
        };
        for prior in run.view.interactions[..end].iter().rev() {
            let Some(markdown) = prior.value.plan_markdown() else {
                continue;
            };
            let same_planner = if root {
                prior.scope.is_root(run.view.remote_session_id.as_deref())
            } else {
                prior.scope.same_owner(&plan.scope)
            };
            if !same_planner {
                continue;
            }
            let decision = PlanDecision::of(&prior.value);
            if matches!(decision, PlanDecision::Approved(_)) {
                return revision;
            }
            if revision.number == 1 && matches!(decision, PlanDecision::Continue(_)) {
                revision.previous = Some(markdown);
            }
            revision.number += 1;
        }
    }
    revision
}

#[derive(Debug, PartialEq, Eq)]
pub enum PlanLine {
    Unchanged(usize),
    Removed(String),
    Added(String),
}

pub fn plan_difference(previous: &str, current: &str) -> Vec<PlanLine> {
    use similar::{Algorithm, DiffTag, capture_diff_slices};
    use std::sync::LazyLock;

    static STYLE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^#{1,6}\s+|\*\*(.+?)\*\*|__(.+?)__|`(.+?)`").unwrap());
    let lines = |markdown: &str| {
        markdown
            .lines()
            .filter_map(|line| {
                let line = STYLE.replace_all(line.trim(), |cap: &regex::Captures<'_>| {
                    [1, 2, 3]
                        .into_iter()
                        .find_map(|index| cap.get(index))
                        .map_or_else(String::new, |m| m.as_str().to_owned())
                });
                (!line.trim().is_empty()).then(|| line.into_owned())
            })
            .collect::<Vec<_>>()
    };
    let before = lines(previous);
    let after = lines(current);
    let mut diff = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &before, &after) {
        match op.tag() {
            DiffTag::Equal => diff.push(PlanLine::Unchanged(op.old_range().len())),
            tag => {
                if matches!(tag, DiffTag::Delete | DiffTag::Replace) {
                    diff.extend(
                        before[op.old_range()]
                            .iter()
                            .cloned()
                            .map(PlanLine::Removed),
                    );
                }
                if matches!(tag, DiffTag::Insert | DiffTag::Replace) {
                    diff.extend(after[op.new_range()].iter().cloned().map(PlanLine::Added));
                }
            }
        }
    }
    diff
}

/// A permission and its tool invocation can carry the same proposal. Keep the actionable entry.
pub(super) fn approval_presents(view: &ViewState, tool: &Scoped<ToolView>, text: &str) -> bool {
    let root = view.remote_session_id.as_deref();
    view.interactions.iter().any(|request| {
        let InteractionBody::Permission {
            tool: name, input, ..
        } = &request.value.body
        else {
            return false;
        };
        if submitted_plan(name.as_deref(), input.as_ref()) != Some(text) {
            return false;
        }
        // The driver can report a rejected plan as a tool error. Its receipt
        // already gives the reason. Unexpected implementation errors still get a row.
        if !is_proposal_tool(&tool.value)
            && !matches!(
                PlanDecision::of(&request.value),
                PlanDecision::Continue(_) | PlanDecision::Dismissed
            )
        {
            return false;
        }
        let same_owner = |scope: &Scope| {
            scope.same_owner(&request.scope) || scope.is_root(root) && request.scope.is_root(root)
        };
        let matches_call = |candidate: &Scoped<ToolView>| match request.scope.item_id.as_deref() {
            Some(id) => candidate.value.id == id,
            None => same_owner(&candidate.scope),
        };
        // Older approvals have no invocation ID. A repeated proposal or reused child
        // tool ID cannot identify one call, so retain the separate records in that case.
        matches_call(tool)
            && view
                .tools
                .iter()
                .filter(|other| {
                    matches_call(other)
                        && submitted_plan(Some(&other.value.name), other.value.input.as_ref())
                            == Some(text)
                })
                .take(2)
                .count()
                == 1
    })
}

pub(super) fn is_proposal_tool(tool: &ToolView) -> bool {
    use fastvibe_core::harness::ToolStatus;
    tool.error.is_none()
        && matches!(
            tool.status,
            ToolStatus::Pending | ToolStatus::Running | ToolStatus::Completed
        )
}

#[cfg(test)]
mod review_tests {
    use super::{PlanLine, plan_difference};

    #[test]
    fn revision_diff_counts_unchanged_lines_and_ignores_presentation_markup() {
        assert_eq!(
            plan_difference(
                "# **步骤**\n\nRead `input`\nRetry\n**Finish**",
                "## 步骤\nRead input\nValidate\n__Finish__",
            ),
            vec![
                PlanLine::Unchanged(2),
                PlanLine::Removed("Retry".into()),
                PlanLine::Added("Validate".into()),
                PlanLine::Unchanged(1),
            ]
        );
    }
}
