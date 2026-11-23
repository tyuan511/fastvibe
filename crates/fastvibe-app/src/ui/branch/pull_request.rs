use super::{
    header::pull_request::{review_label, state_style},
    panel::{icon, label, row, rule},
    status::{StatusRows, Target},
    *,
};
use fastvibe_core::worktree::github::{
    CheckOutcome, CheckRun, PullRequest, PullRequestPlan, PullRequestRead, PullRequestState,
    PullRequestTarget, ReviewStatus, compare_url,
};
use gpui_kit::component::FocusableExt;

impl BranchPanel {
    pub(super) fn sync_pr_elapsed(&mut self, cx: &mut Context<Self>) {
        let running = self
            .data()
            .and_then(|status| PullRequestTarget::from_status(&status))
            .and_then(|target| self.pull_requests.read(cx).entry(&target))
            .is_some_and(|entry| {
                matches!(&entry.read, Some(PullRequestRead::Found(pr)) if
                    pr.checks.iter().any(|check|
                        check.outcome == CheckOutcome::Pending && check.started_ms.is_some()))
            });
        if !running {
            self.pr_elapsed = None;
        } else if self.pr_elapsed.is_none() {
            self.pr_elapsed = Some(cx.spawn(async move |panel, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if panel.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn refresh_pull_request(&self, cx: &mut Context<Self>) {
        if let Some(target) = self
            .data()
            .and_then(|status| PullRequestTarget::from_status(&status))
        {
            self.pull_requests
                .update(cx, |store, cx| store.refresh(&target, cx));
        }
    }

    pub(super) fn pull_request_part(
        &self,
        status: &Status,
        nav: &mut StatusRows<'_>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let target = PullRequestTarget::from_status(status)?;
        let entry = self.pull_requests.read(cx).entry(&target);
        let read = entry.and_then(|entry| entry.read.clone());
        let data = read.as_ref();
        let section = div().min_w_0().flex().flex_col().child(rule(cx));
        let heading = div()
            .h(px(28.))
            .flex()
            .items_center()
            .justify_between()
            .child(label("拉取请求", cx).font_weight(FontWeight::MEDIUM));
        if let Some(PullRequestRead::Found(pr)) = data {
            let update_failed = entry.is_some_and(|entry| entry.update_failed);
            return Some(section.child(self.pull_request_details(
                heading,
                pr,
                update_failed,
                nav,
                cx,
            )));
        }
        let (message, action) = match data {
            None => ("正在读取拉取请求…", None),
            Some(PullRequestRead::MissingCli) => (
                "安装 GitHub CLI 后可查看拉取请求",
                Some(action_link(
                    "branch-install-gh",
                    "安装 GitHub CLI",
                    "https://cli.github.com/".into(),
                    false,
                    cx,
                )),
            ),
            Some(PullRequestRead::SignedOut) => (
                "登录 GitHub CLI 后可查看拉取请求",
                Some(
                    Button::new("branch-gh-login")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .label("复制 gh auth login")
                        .on_click(|_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string("gh auth login".into()))
                        }),
                ),
            ),
            Some(PullRequestRead::Absent) => {
                let plan = PullRequestPlan::from_status(status)?;
                if status
                    .tracking
                    .as_ref()
                    .and_then(|tracking| tracking.push_target.as_ref())
                    .is_some_and(|target| target.publish)
                {
                    return Some(
                        section
                            .child(heading)
                            .child(label("发布分支后可创建拉取请求", cx)),
                    );
                }
                let create = Button::new("branch-create-pr")
                    .focus_ring(false)
                    .small()
                    .compact()
                    .label("创建拉取请求…")
                    .disabled(self.busy(cx).is_some())
                    .on_click(cx.listener(move |panel, _, w, cx| {
                        let plan = plan.clone();
                        panel.with_owner(true, w, cx, move |app, w, cx| {
                            app.open_pull_request_dialog(plan, w, cx)
                        });
                    }));
                ("没有拉取请求", Some(create))
            }
            _ => ("暂时无法读取拉取请求", Some(retry(cx))),
        };
        let mut content = section.child(heading).child(
            div()
                .min_h(px(28.))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(label(message, cx).min_w_0().flex_1())
                .when_some(action, |line, action| {
                    line.child(nav.button(Target::Action("pr-action"), action, true, cx))
                }),
        );
        if matches!(data, Some(PullRequestRead::MissingCli))
            && let Some(url) = compare_url(status)
        {
            content = content.child(nav.button(
                Target::Action("pr-compare"),
                action_link("branch-compare", "在 GitHub 创建…", url, true, cx),
                true,
                cx,
            ));
        }
        Some(content)
    }

    fn pull_request_details(
        &self,
        heading: Div,
        pr: &PullRequest,
        update_failed: bool,
        nav: &mut StatusRows<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (state, state_icon, tone) = state_style(pr.state, cx);
        let note = match pr.state {
            PullRequestState::Merged => {
                pr.settled_ms.map(|ms| format!("{}合并", relative_time(ms)))
            }
            PullRequestState::Closed => {
                pr.settled_ms.map(|ms| format!("{}关闭", relative_time(ms)))
            }
            _ => pr.review.map(|review| review_label(review, &pr.base)),
        };
        let title_url = pr.url.clone();
        let title = row("branch-pr-title")
            .min_h(px(24.))
            .h_auto()
            .py(px(4.))
            .tooltip(pr.title.clone())
            .accessibility_label(format!("#{} {}", pr.number, pr.title))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        label(format!("#{}", pr.number), cx)
                            .flex_shrink_0()
                            .font_features(tabular_numbers()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_clamp(2)
                            .child(pr.title.clone()),
                    ),
            )
            .on_click(cx.listener(move |panel, _, w, cx| {
                let url = title_url.clone();
                panel.with_owner(true, w, cx, move |_, _, cx| cx.open_url(&url));
            }));
        let mut content = div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                heading.child(
                    div()
                        .h(px(18.))
                        .px(px(6.))
                        .gap(px(5.))
                        .rounded(crate::ui::tokens::RADIUS_MD)
                        .flex()
                        .items_center()
                        .bg(tone.opacity(0.10))
                        .text_color(tone)
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(app_icon(state_icon).size(px(12.)))
                        .child(state),
                ),
            )
            .child(nav.button(Target::Action("pr-title"), title, true, cx));
        if !pr.checks.is_empty() {
            let passed = pr
                .checks
                .iter()
                .filter(|run| run.outcome == CheckOutcome::Passed)
                .count();
            let summary = format!("{} 项检查通过 {passed} 项", pr.checks.len());
            content = content.child(
                div()
                    .mt(px(10.))
                    .mb(px(6.))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .gap(px(3.))
                            .children(pr.checks.iter().map(|check| {
                                div().h(px(4.)).min_w_0().flex_1().rounded(px(2.)).bg(
                                    match check.outcome {
                                        CheckOutcome::Passed => cx.theme().success,
                                        CheckOutcome::Failed => cx.theme().danger,
                                        CheckOutcome::Pending => cx.theme().border,
                                    },
                                )
                            })),
                    )
                    .child(
                        label(summary, cx)
                            .flex_shrink_0()
                            .font_features(tabular_numbers()),
                    ),
            );
            for (index, check) in pr.checks.iter().enumerate() {
                content = content.child(check_row(pr.number, index, check, nav, cx));
            }
        }
        let open = action_link("branch-pr-open", "在 GitHub 查看", pr.url.clone(), true, cx);
        content
            .child(
                div()
                    .mt(px(10.))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(nav.button(Target::Action("pr-open"), open, true, cx))
                    .when_some(note, |row, note| {
                        row.child(
                            label(note, cx)
                                .min_w_0()
                                .truncate()
                                .when(pr.review == Some(ReviewStatus::Conflicts), |note| {
                                    note.text_color(cx.theme().danger)
                                }),
                        )
                    }),
            )
            .when(update_failed, |content| {
                content.child(nav.button(Target::Action("pr-retry"), retry(cx), true, cx))
            })
    }
}

fn retry(cx: &Context<BranchPanel>) -> Button {
    Button::new("branch-pr-retry")
        .focus_ring(false)
        .small()
        .compact()
        .label("重试")
        .on_click(cx.listener(|panel, _, _, cx| panel.refresh_pull_request(cx)))
}

fn action_link(
    id: &'static str,
    label: &'static str,
    url: String,
    close: bool,
    cx: &Context<BranchPanel>,
) -> Button {
    Button::new(id)
        .focus_ring(false)
        .small()
        .compact()
        .child(icon("icons/hugeicons/link-square.svg").size(px(12.)))
        .label(label)
        .on_click(cx.listener(move |panel, _, w, cx| {
            let url = url.clone();
            panel.with_owner(close, w, cx, move |_, _, cx| cx.open_url(&url))
        }))
}

fn check_row(
    pr: u64,
    index: usize,
    check: &CheckRun,
    nav: &mut StatusRows<'_>,
    cx: &mut Context<BranchPanel>,
) -> Div {
    let (marker, state) = match (check.outcome, check.started_ms) {
        (CheckOutcome::Passed, _) => (
            app_icon("icons/hugeicons/check.svg")
                .size(px(12.))
                .text_color(cx.theme().success)
                .into_any_element(),
            "已通过",
        ),
        (CheckOutcome::Failed, _) => (
            app_icon("icons/hugeicons/close.svg")
                .size(px(12.))
                .text_color(cx.theme().danger)
                .into_any_element(),
            "失败",
        ),
        (CheckOutcome::Pending, None) => (
            app_icon("icons/hugeicons/timer-02.svg")
                .size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .into_any_element(),
            "排队中",
        ),
        (CheckOutcome::Pending, Some(_)) => (
            Spinner::new().with_size(px(12.)).into_any_element(),
            "运行中",
        ),
    };
    let duration = match (check.outcome, check.started_ms, check.completed_ms) {
        (CheckOutcome::Pending, None, _) => Some("排队中".into()),
        (CheckOutcome::Pending, Some(start), _) => Some(palette::elapsed_label(start, now_ms())),
        (_, Some(start), Some(end)) if end >= start => Some(palette::elapsed_label(start, end)),
        _ => None,
    };
    let body = div()
        .flex()
        .items_center()
        .gap(px(9.))
        .w_full()
        .min_w_0()
        .child(
            div()
                .flex_shrink_0()
                .size(px(13.))
                .flex()
                .items_center()
                .justify_center()
                .child(marker),
        )
        .child(label(check.name.clone(), cx).flex_1().min_w_0().truncate())
        .when_some(duration, |line, duration| {
            line.child(
                label(duration, cx)
                    .flex_shrink_0()
                    .font_features(tabular_numbers()),
            )
        });
    let Some(url) = check.url.clone() else {
        return div()
            .min_h(px(24.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(body);
    };
    let button = row(SharedString::from(format!("branch-check-{pr}-{index}")))
        .h(px(24.))
        .accessibility_label(format!("{}，{state}", check.name))
        .tooltip(check.name.clone())
        .child(body)
        .on_click(move |_, _, cx| cx.open_url(&url));
    nav.button(Target::Check(pr, index), button, true, cx)
}
