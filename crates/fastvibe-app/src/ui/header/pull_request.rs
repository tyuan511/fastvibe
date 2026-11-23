//! Pull request link and preview in the session title bar.
use super::*;
use fastvibe_core::{
    repository::GitHubReference,
    worktree::github::{
        CheckOutcome, PullRequest, PullRequestRead, PullRequestState, ReviewStatus,
    },
};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::hover_card::HoverCard;
use std::sync::Arc;

impl App {
    pub(super) fn pull_request_chip(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let target = self.pull_request_target()?;
        let store = &self.panes.pull_requests;
        let PullRequestRead::Found(pr) = store.read(cx).entry(target)?.read.as_ref()? else {
            return None;
        };
        let (state, icon, _) = state_style(pr.state, cx);
        let status = if live(pr.state) {
            pr.check_outcome().map_or(state, |outcome| match outcome {
                CheckOutcome::Failed => "检查未通过",
                CheckOutcome::Pending => "检查进行中",
                CheckOutcome::Passed => "检查已通过",
            })
        } else {
            state
        };
        let url = pr.url.clone();
        let chip = Button::new("header-pull-request")
            .focus_ring(false)
            .ghost()
            .xsmall()
            .compact()
            .flex_none()
            .h(tokens::CONTROL_XS)
            .px(px(8.))
            .rounded(tokens::RADIUS_MD)
            .bg(cx.theme().secondary)
            .text_color(cx.theme().muted_foreground)
            .hover(|style| {
                style
                    .text_color(cx.theme().foreground)
                    .bg(cx.theme().accent)
            })
            .accessibility_label(format!("拉取请求 #{}，{status}", pr.number))
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .child(app_icon(icon).size(tokens::ICON_SM))
                    .child(
                        div()
                            .font_features(tabular_numbers())
                            .child(format!("#{}", pr.number)),
                    ),
            )
            .on_click(move |_, _, cx| cx.open_url(&url));
        let target = target.clone();
        let store = store.clone();
        Some(
            HoverCard::new("header-pull-request-preview")
                .anchor(Anchor::TopLeft)
                .trigger_style(StyleRefinement::default().flex_none())
                .top(px(4.))
                .p_0()
                .open_delay(Duration::from_millis(400))
                .trigger(chip)
                .content(move |_, window, cx| {
                    match store
                        .read(cx)
                        .entry(&target)
                        .and_then(|entry| entry.read.clone())
                    {
                        Some(PullRequestRead::Found(pr)) => {
                            card(&pr, &store, window, cx).into_any_element()
                        }
                        _ => Empty.into_any_element(),
                    }
                })
                .into_any_element(),
        )
    }
}

pub(in crate::ui) fn state_style(
    state: PullRequestState,
    cx: &gpui_kit::App,
) -> (&'static str, &'static str, Hsla) {
    let theme = cx.theme();
    match state {
        PullRequestState::Open => ("已打开", "icons/hugeicons/pull-request.svg", theme.success),
        PullRequestState::Draft => (
            "草稿",
            "icons/hugeicons/file-edit.svg",
            theme.muted_foreground,
        ),
        PullRequestState::Merged => ("已合并", "icons/hugeicons/git-fork.svg", theme.info),
        PullRequestState::Closed => ("已关闭", "icons/hugeicons/close.svg", theme.danger),
    }
}

pub(in crate::ui) fn review_label(review: ReviewStatus, base: &str) -> String {
    match review {
        ReviewStatus::Draft => "草稿".into(),
        ReviewStatus::Conflicts => format!("与 {base} 有冲突"),
        ReviewStatus::ChecksFailing => "检查未通过".into(),
        ReviewStatus::ReviewRequired => "等待审查".into(),
        ReviewStatus::Approved => "审查已批准".into(),
        ReviewStatus::ChangesRequested => "需要修改".into(),
        ReviewStatus::ChecksPending => "等待检查".into(),
        ReviewStatus::Ready => "可以合并".into(),
    }
}

fn live(state: PullRequestState) -> bool {
    matches!(state, PullRequestState::Open | PullRequestState::Draft)
}

pub(in crate::ui) fn card(
    pr: &PullRequest,
    store: &Entity<panes::PullRequests>,
    window: &Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let avatar = pr.author.as_ref().and_then(|person| {
        let avatar = store.read(cx).avatar(&person.login);
        if avatar.is_none() {
            store.update(cx, |store, cx| store.load_avatar(&person.login, cx));
        }
        avatar
    });
    let theme = cx.theme();
    let (state, icon, color) = state_style(pr.state, cx);
    let reference = GitHubReference::parse(&pr.url)
        .map(|reference| {
            format!(
                "{}/{} #{}",
                reference.owner, reference.repo, reference.number
            )
        })
        .unwrap_or_else(|| format!("#{}", pr.number));
    let time = if live(pr.state) {
        pr.created_ms
    } else {
        pr.settled_ms
    };
    let url = pr.url.clone();
    let mut details = div()
        .w(px(340.).min((window.viewport_size().width - px(24.)).max(px(0.))))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.))
        .px(px(14.))
        .pt(px(14.))
        .pb(px(13.))
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .pl(px(7.))
                        .pr(px(8.))
                        .rounded(px(6.))
                        .bg(color.opacity(0.13))
                        .text_color(color)
                        .font_weight(FontWeight::MEDIUM)
                        .child(app_icon(icon).size(crate::ui::tokens::ICON_SM))
                        .child(state),
                )
                .child(div().flex_1().min_w_0().truncate().child(reference))
                .when_some(time, |row, time| {
                    row.child(
                        div()
                            .flex_none()
                            .font_features(tabular_numbers())
                            .child(relative_time(time)),
                    )
                }),
        )
        .child(
            Button::new("header-pr-preview-title")
                .focus_ring(false)
                .ghost()
                .compact()
                .w_full()
                .min_w_0()
                .h_auto()
                .m_0()
                .p_0()
                .rounded(px(4.))
                .text_color(theme.foreground)
                .accessibility_label(pr.title.clone())
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(3)
                        .child(pr.title.clone()),
                )
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
        .child(
            div()
                .mt(px(-6.))
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.))
                .font_family(theme.mono_font_family.clone())
                .text_size(crate::ui::tokens::TEXT_CAPTION)
                .child(div().max_w_full().truncate().child(pr.head.clone()))
                .child("→")
                .child(div().max_w_full().truncate().child(pr.base.clone())),
        );
    if live(pr.state) {
        details = details.children(checks(pr, cx));
    }
    if pr.author.is_some() || pr.additions > 0 || pr.deletions > 0 || pr.changed_files > 0 {
        details = details.child(attribution(pr, avatar, cx));
    }
    details
}

fn checks(pr: &PullRequest, cx: &gpui_kit::App) -> Option<Div> {
    let outcome = pr.check_outcome();
    if outcome.is_none() && pr.decision.is_none() && !pr.conflicting {
        return None;
    }
    let theme = cx.theme();
    Some(
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .when_some(outcome, |row, outcome| {
                let passed = pr
                    .checks
                    .iter()
                    .filter(|check| check.outcome == CheckOutcome::Passed)
                    .count();
                let icon = match outcome {
                    CheckOutcome::Pending => Spinner::new().xsmall().into_any_element(),
                    CheckOutcome::Failed => app_icon("icons/hugeicons/alert-circle.svg")
                        .size(px(12.))
                        .text_color(theme.danger)
                        .into_any_element(),
                    CheckOutcome::Passed => app_icon("icons/hugeicons/checkmark-circle.svg")
                        .size(px(12.))
                        .text_color(theme.success)
                        .into_any_element(),
                };
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .font_features(tabular_numbers())
                        .child(icon)
                        .child(format!("{passed}/{} 项检查通过", pr.checks.len())),
                )
            })
            .when_some(pr.decision, |row, decision| {
                row.child(review_label(decision, &pr.base))
            })
            .when(pr.conflicting, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            app_icon("icons/hugeicons/alert.svg")
                                .size(px(12.))
                                .text_color(theme.warning),
                        )
                        .child(review_label(ReviewStatus::Conflicts, &pr.base)),
                )
            }),
    )
}

fn attribution(pr: &PullRequest, avatar: Option<Arc<Image>>, cx: &gpui_kit::App) -> Div {
    let theme = cx.theme();
    let mut author = div().flex_1().min_w_0().flex().items_center().gap(px(8.));
    if let Some(person) = &pr.author {
        let name = if person.bot {
            person.login.strip_suffix("[bot]").unwrap_or(&person.login)
        } else {
            person.name.as_deref().unwrap_or(&person.login)
        };
        let initial = name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_default();
        author = author
            .child(
                div()
                    .flex_none()
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.secondary)
                    .border_1()
                    .border_color(theme.border)
                    .child(match avatar {
                        Some(avatar) => img(avatar)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element(),
                        None => div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(initial)
                            .into_any_element(),
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.to_owned()),
                    )
                    .when(
                        !person.bot && !name.eq_ignore_ascii_case(&person.login),
                        |row| row.child(div().min_w_0().truncate().child(person.login.clone())),
                    ),
            )
            .when(person.bot, |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.border)
                        .child("机器人"),
                )
            });
    }
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .font_features(tabular_numbers())
        .child(author)
        .when(pr.additions > 0 || pr.deletions > 0, |row| {
            row.child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_color(theme.success)
                            .child(format!("+{}", pr.additions)),
                    )
                    .child(
                        div()
                            .text_color(theme.danger)
                            .child(format!("−{}", pr.deletions)),
                    ),
            )
        })
        .when(pr.changed_files > 0, |row| {
            row.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(app_icon("icons/hugeicons/file.svg").size(px(12.)))
                    .child(format!("{} 个文件", pr.changed_files)),
            )
        })
}
