use super::status::{StatusRows, Target};
use super::*;
use fastvibe_core::worktree;
use gpui_kit::component::FocusableExt;

pub(super) fn head_name(tree: &worktree::Worktree) -> &str {
    tree.branch.as_deref().unwrap_or_else(|| {
        tree.oid
            .as_deref()
            .and_then(|id| id.get(..7))
            .unwrap_or("HEAD")
    })
}

pub(super) fn branch_label(
    tree: Option<&worktree::Worktree>,
    title: &str,
    compact: bool,
    writing: bool,
    cx: &Context<App>,
) -> Div {
    let short = if title.chars().count() > 28 {
        let tail = title
            .chars()
            .rev()
            .take(13)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>();
        format!("{}…{tail}", title.chars().take(14).collect::<String>())
    } else {
        title.to_owned()
    };
    let icon = if tree.is_some_and(|t| t.branch.is_none() && t.oid.is_some()) {
        "icons/hugeicons/git-commit.svg"
    } else {
        "icons/hugeicons/git-branch.svg"
    };
    let mut chip = environment_label(icon, 14., (!compact).then_some(short));
    let Some(tree) = tree else {
        return chip;
    };
    let muted = cx.theme().muted_foreground;
    let count = |text: String| {
        div()
            .flex_shrink_0()
            .font_features(tabular_numbers())
            .text_color(muted)
            .text_size(tokens::TEXT_CAPTION)
            .child(text)
    };
    if tree.oid.is_none() && tree.branch.is_some() {
        chip = chip.child(count("暂无提交".into()));
    }
    if writing {
        chip = chip.child(Spinner::new().with_size(tokens::ICON_XS));
    } else if tree.upstream.is_none() && tree.branch.is_some() && tree.oid.is_some() {
        chip = chip.child(
            app_icon("icons/hugeicons/cloud-upload.svg")
                .size(tokens::ICON_SM)
                .text_color(muted),
        );
    } else {
        if tree.ahead > 0 {
            chip = chip.child(count(format!("↑{}", tree.ahead)));
        }
        if tree.behind > 0 {
            chip = chip.child(count(format!("↓{}", tree.behind)));
        }
    }
    if let Some(op) = tree.operation {
        let state = tree
            .operation_step
            .map_or_else(|| op.into(), |(step, total)| format!("{op} {step}/{total}"));
        chip = chip.child(count(state));
    }
    if tree.conflicts > 0 {
        chip = chip.child(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(px(3.))
                .text_size(tokens::TEXT_CAPTION)
                .text_color(cx.theme().danger)
                .child(app_icon("icons/hugeicons/alert.svg").size(tokens::ICON_SM))
                .child(tree.conflicts.to_string()),
        );
    }
    chip
}

pub(super) fn row(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .compact()
        .w_full()
        .min_w_0()
        .h(tokens::CONTROL_MD)
        .px(px(8.))
        .rounded(tokens::RADIUS_MD)
}
pub(super) fn label(s: impl Into<SharedString>, cx: &Context<BranchPanel>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(s.into())
}
pub(super) fn rule(cx: &Context<BranchPanel>) -> Div {
    div()
        .h(px(1.))
        .my(px(10.))
        .mx(px(-12.))
        .bg(cx.theme().border)
}

fn section(s: impl Into<SharedString>, cx: &Context<BranchPanel>) -> Div {
    label(s, cx)
        .px(px(4.))
        .pt(px(8.))
        .pb(px(3.))
        .font_weight(FontWeight::MEDIUM)
}
pub(super) fn icon(path: &'static str) -> Icon {
    app_icon(path).size(px(14.))
}
fn line(label: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(13.))
        .child(label.into())
}
fn candidates<'a>(status: &'a Status, query: &str) -> Vec<&'a str> {
    let search = query.trim().to_lowercase();
    let current = status.tree.branch.as_deref();
    let mut names = Vec::new();
    if let Some(branch) = current.filter(|b| b.to_lowercase().contains(&search)) {
        names.push(branch);
    }
    let branches = status
        .branches
        .iter()
        .map(|b| b.name.as_str())
        .filter(|name| Some(*name) != current && name.to_lowercase().contains(&search));
    if let Some(default) = status
        .default_branch
        .as_deref()
        .filter(|name| branches.clone().any(|b| b == *name))
    {
        names.push(default);
    }
    names.extend(branches.filter(|name| Some(*name) != status.default_branch.as_deref()));
    names
}
impl BranchPanel {
    fn create_selected(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.data() else { return };
        let branch = self.input.read(cx).value().trim().to_owned();
        if sync::valid_branch_name(&branch)
            && status.tree.branch.as_ref() != Some(&branch)
            && !status.branches.iter().any(|b| b.name == branch)
        {
            self.run(
                Operation::Checkout {
                    branch,
                    create: true,
                    revision: status.changes.revision.clone(),
                },
                w,
                cx,
            );
        }
    }
    pub(super) fn submit_name_or_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.data() else { return };
        let query = self.input.read(cx).value().to_string();
        match self.page {
            Page::Name => self.create_selected(w, cx),
            Page::Search => {
                if let Some(name) = candidates(&status, &query).get(self.highlighted) {
                    self.select_branch(name.to_string(), w, cx);
                } else if sync::valid_branch_name(query.trim())
                    && status.tree.branch.as_deref() != Some(query.trim())
                    && !status.branches.iter().any(|b| b.name == query.trim())
                {
                    self.create_selected(w, cx);
                } else {
                    self.search(true, w, cx);
                }
            }
            _ => {}
        }
    }
    fn heading(&self, title: &str, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("branch-back")
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .size(px(26.))
                    .p_0()
                    .child(icon("icons/hugeicons/arrow-left.svg"))
                    .accessibility_label("返回分支状态")
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.page = Page::Status;
                        p.focus_on_load = true;
                        cx.notify();
                    })),
            )
            .child(line(title.to_owned()).font_weight(FontWeight::SEMIBOLD))
    }
    fn picker(&self, status: &Status, naming: bool, cx: &Context<Self>) -> Div {
        let query = self.input.read(cx).value();
        let value = query.trim();
        let names = candidates(status, value);
        let valid = sync::valid_branch_name(value)
            && status.tree.branch.as_deref() != Some(value)
            && !status.branches.iter().any(|b| b.name == value);
        let create = if valid {
            format!("创建「{value}」")
        } else {
            "新建分支…".into()
        };
        let search = Input::new(&self.input)
            .focus_ring(false)
            .small()
            .prefix(icon("icons/hugeicons/search.svg"))
            .w_full();
        let mut view = div().w(px(276.)).flex().flex_col().gap_1();
        if naming {
            return view
                .child(self.heading("创建分支", cx))
                .child(search)
                .child(
                    div().flex().justify_end().child(
                        Button::new("create-local-branch")
                            .focus_ring(false)
                            .primary()
                            .small()
                            .label("创建并切换")
                            .disabled(!valid || self.busy(cx).is_some())
                            .on_click(cx.listener(|p, _, w, cx| p.create_selected(w, cx))),
                    ),
                );
        }
        let count = names.len();
        view = view.child(search).capture_key_down(cx.listener(
            move |p, event: &KeyDownEvent, w, cx| {
                if !matches!(event.keystroke.key.as_str(), "up" | "down")
                    || p.input
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                {
                    return;
                }
                if event.keystroke.key == "up" {
                    p.highlighted = p.highlighted.checked_sub(1).unwrap_or(count);
                } else {
                    p.highlighted = (p.highlighted + 1) % (count + 1);
                }
                // Each scroll child contains its row and optional section heading.
                p.scroll.scroll_to_item(p.highlighted);
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            },
        ));
        let mut choices = div()
            .id("branch-choices")
            .flex()
            .flex_col()
            .max_h(px(360.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        let mut recent = false;
        for (i, name) in names.into_iter().enumerate() {
            let current = status.tree.branch.as_deref() == Some(name);
            let header = if current {
                Some("此会话")
            } else if !recent {
                recent = true;
                Some("最近分支")
            } else {
                None
            };
            let info = status.branches.iter().find(|b| b.name == name);
            let linked = info.and_then(|b| b.worktree.as_ref());
            let detail = if current {
                status
                    .tracking
                    .as_ref()
                    .and_then(|t| t.ahead)
                    .filter(|n| *n > 0)
                    .map(|n| format!("↑{n}"))
            } else if linked.is_some() {
                Some("在工作树中".into())
            } else if status.default_branch.as_deref() == Some(name) {
                Some("默认".into())
            } else {
                info.and_then(|b| b.committed_ms).map(relative_time)
            };
            let name = name.to_owned();
            let choose = name.clone();
            let button = row(SharedString::from(format!("branch-choice-{name}")))
                .gap_2()
                .when(i == self.highlighted, |b| b.bg(cx.theme().accent))
                .when_some(linked, |b, p| b.tooltip(p.display().to_string()))
                .accessibility_label(name.clone())
                .disabled(self.busy(cx).is_some())
                .child(
                    div()
                        .w(px(14.))
                        .when(current, |d| d.child(icon("icons/hugeicons/check.svg"))),
                )
                .child(icon(if linked.is_some() {
                    "icons/hugeicons/folder-links.svg"
                } else {
                    "icons/hugeicons/git-branch.svg"
                }))
                .child(line(name))
                .when_some(detail, |b, text| b.child(label(text, cx)))
                .on_click(cx.listener(move |p, _, w, cx| p.select_branch(choose.clone(), w, cx)));
            choices = choices.child(
                div()
                    .when_some(header, |d, t| d.child(section(t, cx)))
                    .child(button),
            );
        }
        view.child(
            choices.child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        row("branch-new")
                            .child(icon("icons/hugeicons/add.svg"))
                            .child(line(create))
                            .when(self.highlighted == count, |b| b.bg(cx.theme().accent))
                            .disabled(self.busy(cx).is_some())
                            .on_click(cx.listener(move |p, _, w, cx| {
                                if valid {
                                    p.create_selected(w, cx)
                                } else {
                                    p.search(true, w, cx)
                                }
                            })),
                    ),
            ),
        )
    }
    fn sync_row(&self, status: &Status, nav: &mut StatusRows<'_>, cx: &mut Context<Self>) -> Div {
        let tracking = status.tracking.as_ref();
        let changes = if status.unborn {
            "暂无提交".into()
        } else if status.tree.branch.is_none() {
            "分离 HEAD".into()
        } else if let Some((a, b)) = tracking.and_then(|t| t.ahead.zip(t.behind)) {
            format!("领先 {a} · 落后 {b}")
        } else {
            "未跟踪上游".into()
        };
        let pull = tracking
            .filter(|t| t.ahead == Some(0) && t.behind.is_some_and(|n| n > 0))
            .and_then(|t| Some((t.branch.clone(), t.upstream.clone()?)));
        let push = tracking.and_then(|t| Some((t.branch.clone(), t.push_target.clone()?)));
        let busy = self.busy(cx).is_some();
        let push_label = if push.as_ref().is_some_and(|(_, p)| p.publish) {
            "发布"
        } else {
            "推送"
        };
        let push_enabled = !status.unborn
            && !busy
            && tracking.zip(push.as_ref()).is_some_and(|(t, (_, target))| {
                target.publish
                    || t.ahead != Some(0)
                    || t.upstream.as_deref()
                        != Some(&format!("{}/{}", target.remote, target.branch))
            });
        let can_pull = pull.is_some() && !busy;
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(label(changes, cx).flex_1().min_w_0().truncate())
            .child(
                nav.button(
                    Target::Action("pull"),
                    Button::new("branch-pull")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .label("拉取")
                        .on_click(cx.listener(move |p, _, w, cx| {
                            if let Some((b, upstream)) = &pull {
                                p.run(Operation::Pull(b.clone(), upstream.clone()), w, cx);
                            }
                        })),
                    can_pull,
                    cx,
                ),
            )
            .child(
                nav.button(
                    Target::Action("push"),
                    Button::new("branch-push")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .label(push_label)
                        .on_click(cx.listener(move |p, _, w, cx| {
                            if let Some((b, t)) = &push {
                                if t.publish
                                    || p.data().is_some_and(|s| {
                                        s.default_branch.as_ref() == Some(&t.branch)
                                    })
                                {
                                    p.page = Page::PushConfirmation(b.clone(), t.clone());
                                    cx.notify();
                                } else {
                                    p.run(Operation::Push(b.clone(), t.clone()), w, cx)
                                }
                            }
                        })),
                    push_enabled,
                    cx,
                ),
            )
    }
    fn status_view(
        &self,
        status: &Status,
        initial: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut nav = StatusRows::new(w);
        let remote = status.remote.clone();
        let hint = match &remote {
            None => "未配置远端".into(),
            Some(remote) => match status.last_fetched_ms {
                Some(ms) => format!("{remote} · {}获取", relative_time(ms)),
                None => format!("{remote} · 尚未获取更新"),
            },
        };
        let can_fetch = remote.is_some() && self.busy(cx).is_none();
        let head = head_name(&status.tree);
        let name = row("branch-show-picker")
            .child(icon(if status.tree.branch.is_none() {
                "icons/hugeicons/git-commit.svg"
            } else {
                "icons/hugeicons/git-branch.svg"
            }))
            .child(line(head.to_owned()).font_weight(FontWeight::SEMIBOLD))
            .accessibility_label("切换分支")
            .tooltip("搜索或创建分支")
            .on_click(cx.listener(|p, _, w, cx| p.search(false, w, cx)));
        let fetch = Button::new("branch-fetch")
            .focus_ring(false)
            .ghost()
            .compact()
            .size(px(26.))
            .p_0()
            .accessibility_label("获取远端更新")
            .tooltip("获取远端更新")
            .child(icon("icons/hugeicons/refresh.svg"))
            .on_click(cx.listener(move |p, _, w, cx| {
                if let Some(remote) = &remote {
                    p.run(Operation::Fetch(remote.clone()), w, cx);
                }
            }));
        let mut body = div()
            .w(px(332.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        nav.button(Target::Action("switch"), name, true, cx)
                            .flex_1(),
                    )
                    .child(nav.button(Target::Action("fetch"), fetch, can_fetch, cx)),
            )
            .child(label(hint, cx).pl(px(21.)).mb(px(6.)))
            .child(self.sync_row(status, &mut nav, cx));
        let mut seen = HashSet::new();
        let files = status
            .changes
            .files
            .iter()
            .rev()
            .filter(|c| seen.insert(c.path.clone()))
            .collect::<Vec<_>>();
        let mut files = files;
        files.reverse();
        if !files.is_empty() {
            let stats = status
                .changes
                .line_counts
                .values()
                .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
            let can_commit = self.busy(cx).is_none()
                && status.tree.operation.is_none()
                && status.tree.conflicts == 0;
            let commit = Button::new("branch-commit")
                .focus_ring(false)
                .small()
                .compact()
                .label("提交")
                .on_click(cx.listener(|p, _, w, cx| {
                    p.with_owner(true, w, cx, |app, w, cx| {
                        app.open_commit_dialog(None, w, cx)
                    })
                }));
            body = body.child(rule(cx)).child(
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(label("工作区变更", cx))
                    .child(super::status::counts(stats, cx))
                    .child(div().flex_1())
                    .child(nav.button(Target::Action("commit"), commit, can_commit, cx)),
            );
            for (i, change) in files.iter().take(6).enumerate() {
                let open = (*change).clone();
                let button = super::status::file_button(
                    format!("branch-change-{i}").into(),
                    &change.path,
                    change.old_path.as_deref(),
                    change.status,
                    false,
                    None,
                    cx,
                )
                .on_click(cx.listener(move |p, _, w, cx| p.changes(Some(open.clone()), w, cx)));
                body =
                    body.child(nav.button(Target::Change(change.path.clone()), button, true, cx));
            }
            if files.len() > 6 {
                let more = row("branch-more-changes")
                    .h(px(28.))
                    .child(label(format!("另有 {} 个文件", files.len() - 6), cx))
                    .on_click(cx.listener(|p, _, w, cx| p.changes(None, w, cx)));
                body = body.child(nav.button(Target::Action("more-changes"), more, true, cx));
            }
        }
        if let Some(pr) = self.pull_request_part(status, &mut nav, cx) {
            body = body.child(pr);
        }
        if !status.commits.is_empty() {
            body = body.child(rule(cx)).child(
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(label("此分支上的提交", cx))
                    .child(label(format!("{} 个", status.commits.len()), cx)),
            );
            let count = if self.show_all_commits {
                status.commits.len()
            } else {
                status.commits.len().min(5)
            };
            if count < status.commits.len() {
                let more = row("more-commits")
                    .h(px(26.))
                    .child(label(
                        format!("查看较早的 {} 个提交", status.commits.len() - count),
                        cx,
                    ))
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.show_all_commits = true;
                        cx.notify();
                    }));
                body = body.child(nav.button(Target::Action("more-commits"), more, true, cx));
            }
            for commit in status.commits[..count].iter().rev() {
                body = body.child(self.commit_row(commit, &mut nav, cx));
            }
        }
        let path = status.tree.root.display().to_string();
        let copy = Button::new("copy-git-root")
            .focus_ring(false)
            .ghost()
            .compact()
            .size(px(22.))
            .p_0()
            .accessibility_label("复制工作树路径")
            .tooltip("复制路径")
            .child(icon("icons/hugeicons/copy.svg"))
            .on_click({
                let path = path.clone();
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
            });
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .mt(px(8.))
                .pt(px(10.))
                .border_t_1()
                .border_color(cx.theme().border)
                .child(icon(if status.tree.linked {
                    "icons/hugeicons/folder-links.svg"
                } else {
                    "icons/hugeicons/folder.svg"
                }))
                .child(
                    label(path, cx)
                        .font_family(cx.theme().mono_font_family.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(nav.button(Target::Action("copy-root"), copy, true, cx)),
        );
        nav.finish(body, self, initial, head.to_owned(), cx)
    }
}
impl Render for BranchPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let initial = self.focus_on_load && self.data().is_some();
        if initial {
            self.focus_on_load = false;
            if matches!(self.page, Page::Search) {
                self.focus_input(w, cx);
            }
        }
        let body = match (&self.page, &self.status) {
            (_, Some(Err(error))) => div().w(px(280.)).child(label(error.clone(), cx)).child(
                Button::new("retry-git-status")
                    .focus_ring(false)
                    .small()
                    .label("重试")
                    .on_click(cx.listener(|p, _, _, cx| p.refresh(cx))),
            ),
            (_, Some(Ok(None))) => div().child(label("此目录不在 Git 工作树中", cx)),
            (_, None) => div().w(px(276.)).child(label("正在读取工作树…", cx)),
            (Page::Search | Page::Name, Some(Ok(Some(status)))) => {
                self.picker(status, matches!(self.page, Page::Name), cx)
            }
            (Page::Status, Some(Ok(Some(status)))) => self.status_view(status, initial, w, cx),
            (Page::PushConfirmation(branch, target), _) => {
                let op = Operation::Push(branch.clone(), target.clone());
                div()
                    .w(px(290.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.heading(op.label(), cx))
                    .child(div().text_size(px(13.)).child(format!(
                        "将 {branch} 推送到 {}/{}。",
                        target.remote, target.branch
                    )))
                    .child(
                        Button::new("confirm-branch-push")
                            .focus_ring(false)
                            .primary()
                            .small()
                            .label(op.label())
                            .disabled(self.busy(cx).is_some())
                            .on_click(cx.listener(move |p, _, w, cx| {
                                p.page = Page::Status;
                                p.run(op.clone(), w, cx)
                            })),
                    )
            }
        };
        div()
            .id("git-panel-body")
            .track_scroll(&self.status_scroll)
            .max_h((w.viewport_size().height - px(76.)).min(px(752.)))
            .overflow_y_scroll()
            .child(body)
            .when_some(self.busy(cx), |b, name| {
                b.child(label(format!("正在{name}…"), cx))
            })
            .when_some(self.commit_menu.as_ref(), |b, (position, menu)| {
                b.child(
                    deferred(
                        anchored()
                            .position(*position)
                            .snap_to_window_with_margin(px(8.))
                            .child(menu.clone()),
                    )
                    .with_priority(gpui_kit::base::POPUP_PRIORITY + 1),
                )
            })
    }
}
