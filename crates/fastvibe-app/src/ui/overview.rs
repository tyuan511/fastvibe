use gpui_kit::component::FocusableExt;
mod data;
mod flow;
mod inbox;
mod timeline;

use super::workspace::{empty, subtle};
use super::*;
use data::Facts;
pub(super) use data::OverviewData;
use fastvibe_core::{
    Session,
    harness::model::{PlanStepStatus, PlanView},
};
use gpui_kit::component::Selectable;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum OverviewView {
    Inbox,
    #[default]
    Flow,
    Timeline,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct OverviewPreferences {
    view: OverviewView,
    group_by_project: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum OverviewStatus {
    Ready,
    Waiting,
    Running,
    Stopped,
}
const STATES: [OverviewStatus; 4] = [
    OverviewStatus::Ready,
    OverviewStatus::Waiting,
    OverviewStatus::Running,
    OverviewStatus::Stopped,
];
impl OverviewStatus {
    pub(super) fn for_session(status: SessionStatus, unread: bool) -> Option<Self> {
        match status {
            SessionStatus::WaitingForYou => Some(Self::Waiting),
            SessionStatus::Failed => Some(Self::Stopped),
            SessionStatus::Running => Some(Self::Running),
            SessionStatus::Idle => unread.then_some(Self::Ready),
        }
    }

    pub(super) fn counts_for_you(self) -> bool {
        matches!(self, Self::Ready | Self::Waiting)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Waiting => "等你处理",
            Self::Running => "运行中",
            Self::Ready => "可交付",
            Self::Stopped => "已停下",
        }
    }
    fn color(self, cx: &gpui_kit::App) -> Hsla {
        match self {
            Self::Waiting => cx.theme().warning,
            Self::Running => cx.theme().info,
            Self::Ready => cx.theme().success,
            Self::Stopped => cx.theme().danger,
        }
    }
    fn dot(self, cx: &gpui_kit::App) -> Div {
        div()
            .flex_shrink_0()
            .size(px(7.))
            .rounded_full()
            .bg(self.color(cx))
    }
}

struct OverviewSession<'a> {
    session: &'a Session,
    project: &'a str,
    status: OverviewStatus,
    facts: Option<&'a Facts>,
    live_start: Option<u64>,
}

impl OverviewSession<'_> {
    fn plan(&self) -> Option<&PlanView> {
        self.facts?
            .outputs
            .checklist
            .as_ref()
            .filter(|p| !p.entries.is_empty())
    }

    fn current(&self) -> String {
        match self.status {
            OverviewStatus::Waiting => self
                .facts
                .map(|f| f.outputs.waiting)
                .filter(|n| *n > 0)
                .map(|n| format!("{n} 个请求在等你回答"))
                .unwrap_or_else(|| "在等你回答".into()),
            OverviewStatus::Stopped => "上一轮失败了".into(),
            OverviewStatus::Running => self
                .plan()
                .and_then(|p| {
                    p.entries
                        .iter()
                        .find(|e| PlanStepStatus::from_wire(&e.status) == PlanStepStatus::Active)
                })
                .map(|e| e.content.as_str())
                .unwrap_or("进行中")
                .into(),
            OverviewStatus::Ready => self
                .facts
                .and_then(|f| f.outputs.reply.as_deref())
                .map(|s| fastvibe_app::presentation::file_refs::citation_labels(s).into_owned())
                .unwrap_or_else(|| workspace::run_state_text(self.session.state).to_owned()),
        }
    }

    fn time(&self) -> String {
        if self.status == OverviewStatus::Running
            && let Some(start) = self
                .live_start
                .or_else(|| self.facts?.outputs.latest_started_ms)
        {
            return palette::elapsed_label(start, now_ms());
        }
        relative_time(self.session.updated_ms)
    }
}

impl App {
    fn overview_sessions(&self) -> Vec<OverviewSession<'_>> {
        let live = self.controller.running();
        let mut rows: Vec<_> = self
            .controller
            .snapshot
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .filter_map(|session| {
                let status =
                    OverviewStatus::for_session(self.session_row_status(session), session.unread)?;
                let project = self
                    .controller
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| p.id == session.project_id && !p.archived)?;
                Some(OverviewSession {
                    session,
                    status,
                    project: &project.name,
                    facts: self.workspace.overview_data.rows.get(&session.id),
                    live_start: live
                        .values()
                        .find(|r| r.session_id == session.id)
                        .map(|r| r.started_ms),
                })
            })
            .collect();
        rows.sort_by_key(|r| (r.status, std::cmp::Reverse(r.session.updated_ms)));
        rows
    }

    fn overview_preferences(
        &mut self,
        prefs: OverviewPreferences,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self
            .controller
            .repo
            .set_preference_value("overview", &prefs)
        {
            Ok(()) => {
                if self.workspace.overview.view != prefs.view {
                    self.workspace.inbox_selection = None;
                    self.workspace.inbox_expanded.clear();
                }
                self.workspace.overview = prefs;
                cx.notify();
            }
            Err(e) => self.report(e, w, cx),
        }
    }

    fn overview_modes(&self, cx: &Context<Self>) -> Div {
        let prefs = self.workspace.overview;
        let segment = || {
            div()
                .flex()
                .items_center()
                .rounded(px(8.))
                .bg(cx.theme().secondary)
                .p(px(2.))
        };
        let mut modes = div().flex().items_center().flex_wrap().gap(px(8.));
        if prefs.view == OverviewView::Flow {
            let mut groups = segment().id("overview-groups").aria_label("分组");
            for (i, (by_project, label)) in [(false, "按状态"), (true, "按项目")]
                .into_iter()
                .enumerate()
            {
                groups = groups.child(
                    Button::new(("overview-group-by", i))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label(label)
                        .selected(prefs.group_by_project == by_project)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.overview_preferences(
                                OverviewPreferences {
                                    group_by_project: by_project,
                                    ..prefs
                                },
                                w,
                                cx,
                            )
                        })),
                );
            }
            modes = modes.child(groups);
        }
        let mut views = segment().id("overview-views").aria_label("视图");
        for (i, (view, label, icon)) in [
            (OverviewView::Inbox, "Inbox", "icons/hugeicons/inbox.svg"),
            (OverviewView::Flow, "Flow", "icons/hugeicons/workflow.svg"),
            (
                OverviewView::Timeline,
                "Timeline",
                "icons/hugeicons/calendar.svg",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            views = views.child(
                Button::new(("overview-view", i))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .selected(prefs.view == view)
                    .accessibility_label(label)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(app_icon(icon).size(px(14.)))
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.overview_preferences(OverviewPreferences { view, ..prefs }, w, cx)
                    })),
            );
        }
        modes.child(views)
    }

    pub(super) fn overview_page(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let mut rows = self.overview_sessions();
        let mut page = div().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(16.))
                .child(
                    div()
                        .child(
                            div()
                                .text_size(px(if width < px(620.) { 20. } else { 24. }))
                                .font_weight(FontWeight::MEDIUM)
                                .child("总览"),
                        )
                        .child(subtle(format!("{} 个会话有需要你看的内容", rows.len()), cx)),
                )
                .child(self.overview_modes(cx)),
        );
        if rows.is_empty() {
            return page.child(
                empty(
                    "一切安静",
                    "会话在运行、等你回答、失败，或完成后有你没看过的内容时，会出现在这里。",
                    cx,
                )
                .min_h(px(360.)),
            );
        }
        if self.workspace.overview.view == OverviewView::Inbox {
            return page.child(self.inbox(&rows, width, cx));
        }
        let active = self.workspace.status_filter;
        let mut counts = div()
            .mt(px(20.))
            .mb(px(14.))
            .flex()
            .gap(px(8.))
            .flex_wrap()
            .id("overview-counts")
            .aria_label("状态");
        for (i, status) in STATES.into_iter().map(Some).chain([None]).enumerate() {
            let count = rows
                .iter()
                .filter(|r| status.is_none_or(|s| r.status == s))
                .count();
            let label = status.map(OverviewStatus::label).unwrap_or("全部");
            let button = Button::new(("overview-filter", i))
                .focus_ring(false)
                .ghost()
                .h(px(40.))
                .px(px(14.))
                .rounded(crate::ui::tokens::RADIUS_XL)
                .border_1()
                .border_color(cx.theme().border)
                .selected(active == status)
                .accessibility_label(format!("{label} {count}"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(17.))
                                .text_color(
                                    status.map(|s| s.color(cx)).unwrap_or(cx.theme().foreground),
                                )
                                .child(count.to_string()),
                        )
                        .child(
                            div()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .child(label),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.status_filter =
                        status.filter(|s| Some(*s) != this.workspace.status_filter);
                    cx.notify();
                }));
            counts = counts.child(
                div()
                    .when(status.is_none(), |el| el.ml_auto())
                    .child(button),
            );
        }
        page = page.child(counts);
        rows.retain(|r| active.is_none_or(|s| r.status == s));
        if rows.is_empty() {
            return page.child(subtle("这个状态下没有内容。", cx));
        }
        page.child(match self.workspace.overview.view {
            OverviewView::Flow => self.session_table(&rows, width, cx),
            OverviewView::Timeline => self.run_timeline(&rows, width, cx),
            OverviewView::Inbox => unreachable!(),
        })
    }
}

fn status_heading(status: OverviewStatus, count: usize, note: bool, cx: &gpui_kit::App) -> Div {
    let hint = match status {
        OverviewStatus::Ready => "已完成，你还没看",
        OverviewStatus::Waiting => "在等你回答",
        OverviewStatus::Stopped => "失败或卡住",
        OverviewStatus::Running => "",
    };
    div()
        .h(px(34.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(crate::ui::tokens::TEXT_CAPTION)
        .child(status.dot(cx))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(status.label()),
        )
        .child(subtle(count.to_string(), cx))
        .when(note && !hint.is_empty(), |el| el.child(subtle(hint, cx)))
}

fn table(cx: &gpui_kit::App) -> Div {
    div()
        .rounded(px(12.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn unread_and_pending_chats_share_the_sidebar_count() {
        use OverviewStatus::*;
        assert_eq!(
            OverviewStatus::for_session(SessionStatus::Idle, false),
            None
        );
        for (status, unread, expected, badge) in [
            (SessionStatus::Idle, true, Ready, true),
            (SessionStatus::WaitingForYou, false, Waiting, true),
            (SessionStatus::Running, true, Running, false),
            (SessionStatus::Failed, true, Stopped, false),
        ] {
            assert_eq!(OverviewStatus::for_session(status, unread), Some(expected));
            assert_eq!(expected.counts_for_you(), badge);
        }
        assert_eq!(STATES, [Ready, Waiting, Running, Stopped]);
    }

    #[::core::prelude::v1::test]
    fn overview_preferences_round_trip_and_missing_fields_take_the_default() -> anyhow::Result<()> {
        let partial: OverviewPreferences = serde_json::from_str("{}")?;
        assert_eq!(partial.view, OverviewView::Flow);
        assert!(!partial.group_by_project);
        let repo = Repository::memory()?;
        let prefs = OverviewPreferences {
            view: OverviewView::Timeline,
            group_by_project: true,
        };
        repo.set_preference_value("overview", &prefs)?;
        assert_eq!(repo.preference_value("overview")?, Some(prefs));
        Ok(())
    }
}
