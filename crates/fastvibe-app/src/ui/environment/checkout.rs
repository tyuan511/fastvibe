use super::*;
use fastvibe_core::{
    Project,
    worktree::draft::{self, Base, Choice},
};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::popover::Popover;
use std::{cell::Cell, rc::Rc};

mod motion;
use motion::PageMotion;

impl App {
    pub(in crate::ui) fn checkout_project(&self) -> Option<&Project> {
        let p = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == self.controller.snapshot.active_project && !p.scratch)?;
        if self
            .controller
            .view
            .as_ref()
            .is_some_and(|v| !v.runs.is_empty())
            || self.controller.active().is_some_and(|s| {
                s.checkout.is_some()
                    || s.routine_id.is_some()
                    || s.binding.is_some()
                    || s.working_directory != p.path
            })
        {
            return None;
        }
        Some(p)
    }
    pub(in crate::ui) fn requires_checkout(&self) -> bool {
        self.controller
            .active()
            .is_some_and(|s| s.checkout.is_some())
            || self.checkout_project().is_some_and(|p| p.checkout.enabled)
    }
    pub(in crate::ui) fn checkout_name_valid(&self) -> bool {
        !self.checkout_project().is_some_and(|p| {
            p.checkout.enabled
                && self.controller.active().is_some_and(|s| {
                    !s.checkout_slug.is_empty()
                        && p.worktree_settings.named_branch(&s.checkout_slug).is_err()
                })
        })
    }
    pub(in crate::ui) fn checkout_note(&self, cx: &Context<Self>) -> Option<Div> {
        let p = self.checkout_project()?;
        let tree = self.current_worktree()?;
        let line = div()
            .mt(px(10.))
            .h(px(20.))
            .min_w_0()
            .px(px(11.))
            .flex()
            .items_center()
            .gap(px(6.));
        if !p.checkout.enabled {
            return Some(line);
        }
        let base = base_label(&p.checkout, tree);
        let base = match (
            &p.checkout.base,
            &tree.branch,
            tree.oid.as_deref().and_then(|oid| oid.get(..7)),
        ) {
            (None, Some(_), Some(oid)) => format!("{base} 的 {oid}"),
            _ => base.to_owned(),
        };
        let slug = self
            .controller
            .active()
            .map_or("", |s| s.checkout_slug.as_str());
        let note = if slug.is_empty() {
            format!("从 {base} 切出新分支，发送时按消息起名。")
        } else {
            p.worktree_settings.named_branch(slug).map_or_else(
                |e| e.to_string(),
                |name| format!("从 {base} 切出新分支 {name}。"),
            )
        };
        Some(
            line.text_size(px(12.))
                .text_color(if self.checkout_name_valid() {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().danger
                })
                .child(
                    app_icon("icons/hugeicons/git-fork.svg")
                        .size(px(12.))
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(note)),
        )
    }

    pub(in crate::ui) fn submit_checkout(
        &mut self,
        id: Uuid,
        prompt: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_checkout_after(id, prompt, None, w, cx);
    }
    pub(super) fn submit_checkout_after(
        &mut self,
        id: Uuid,
        prompt: String,
        action: Option<fastvibe_core::repository::SetupAction>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.checkout_name_valid() {
            self.report("请检查工作树分支名", w, cx);
            return;
        }
        let job = match self
            .controller
            .prepare_checkout_after(id, prompt.clone(), action)
        {
            Ok(job) => job,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        };
        self.checkout_panel = None;
        let editor = self.draft.entity_id();
        let host = self.panes.host().unwrap_or_else(|| cx.weak_entity());
        let prepared = cx.background_spawn(async move { job() });
        // The window host owns delivery even if the originating split pane is closed.
        w.spawn(cx, async move |w| {
            let result = prepared.await;
            let _ = w.update(|w, cx| {
                let _ = host.update(cx, |app, cx| {
                    match app.controller.finish_checkout_job(id, result) {
                        Ok((run, events)) => {
                            app.watch_run(run, events, w, cx);
                            let peers = app.panes.peers().cloned().collect::<Vec<_>>();
                            app.finish_checkout_editor(id, editor, &prompt, w, cx);
                            for peer in peers {
                                peer.update(cx, |p, cx| {
                                    p.finish_checkout_editor(id, editor, &prompt, w, cx)
                                });
                            }
                        }
                        Err(e) => app.report(e, w, cx),
                    }
                    app.worktrees_changed(w, cx);
                    cx.notify();
                });
            });
        })
        .detach();
        self.catalog_changed(w, cx);
        cx.notify();
    }
    fn finish_checkout_editor(
        &mut self,
        id: Uuid,
        editor: EntityId,
        prompt: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session == Some(id)
            && self.draft.entity_id() == editor
            && self.draft.read(cx).value().as_ref() == prompt
        {
            self.bind_draft(w, cx);
            self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
        }
    }

    pub(super) fn checkout_button(
        &self,
        p: &Project,
        tree: &Worktree,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (label, icon) = if p.checkout.enabled {
            ("Worktree", "icons/hugeicons/git-fork.svg")
        } else {
            (
                "本地",
                if tree.branch.is_some() {
                    "icons/hugeicons/git-branch.svg"
                } else {
                    "icons/hugeicons/git-commit.svg"
                },
            )
        };
        let base = if p.checkout.enabled {
            base_label(&p.checkout, tree)
        } else {
            current_label(tree)
        };
        let caption = format!("{label} · {base}");
        let button = bar_button("composer-branch", "工作位置", false, cx)
            .max_w_full()
            .tooltip(caption.clone())
            .accessibility_label(format!("工作位置 · {caption}"))
            .disabled(
                self.controller
                    .active()
                    .is_some_and(|s| self.controller.preparing_checkout(s.id)),
            )
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .child(app_icon(icon).size(tokens::ICON_SM).flex_shrink_0())
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(div().flex_shrink_0().child(format!("{label} ·")))
                            .child(div().min_w_0().truncate().child(base.to_owned())),
                    ),
            );
        let owner = cx.weak_entity();
        let panel = self.checkout_panel.clone();
        Popover::new("new-session-worktree")
            .trigger_style(StyleRefinement::default().min_w_0())
            .p_0()
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .open(panel.is_some())
            .trigger(button)
            .on_open_change(move |open, w, cx| {
                let _ = owner.update(cx, |app, cx| {
                    app.checkout_panel = if *open {
                        app.checkout_project().cloned().and_then(|project| {
                            let tree = app.current_worktree()?.clone();
                            let slug = app
                                .controller
                                .active()
                                .map_or(String::new(), |s| s.checkout_slug.clone());
                            let owner = cx.weak_entity();
                            Some(cx.new(|cx| CheckoutPanel::new(owner, project, tree, slug, w, cx)))
                        })
                    } else {
                        None
                    };
                    cx.notify();
                });
            })
            .content(move |_, _, _| div().children(panel.clone()))
            .into_any_element()
    }
}

fn current_label(tree: &Worktree) -> &str {
    tree.branch
        .as_deref()
        .or_else(|| tree.oid.as_deref().and_then(|oid| oid.get(..7)))
        .unwrap_or(&tree.head)
}

fn base_label<'a>(choice: &'a Choice, tree: &'a Worktree) -> &'a str {
    choice
        .base
        .as_deref()
        .map(draft::short_ref)
        .unwrap_or_else(|| current_label(tree))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Home,
    Base,
    Name,
}

struct BaseOption {
    reference: Option<String>,
    name: String,
    remote: bool,
    at: Option<u64>,
}

enum BaseHighlight {
    FirstMatch,
    Current,
    Reference(String),
}

impl BaseHighlight {
    fn at(&self, options: &[BaseOption]) -> Option<usize> {
        match self {
            Self::FirstMatch => (!options.is_empty()).then_some(0),
            Self::Current => options.iter().position(|option| option.reference.is_none()),
            Self::Reference(reference) => options
                .iter()
                .position(|option| option.reference.as_ref() == Some(reference)),
        }
    }

    fn reference(&self) -> Option<&str> {
        match self {
            Self::Reference(reference) => Some(reference),
            _ => None,
        }
    }
}

fn base_options(
    tree: &Worktree,
    refs: &[Base],
    selected: Option<&str>,
    highlighted: Option<&str>,
    query: &str,
) -> Vec<BaseOption> {
    let query = query.trim().to_lowercase();
    let mut options = vec![BaseOption {
        reference: None,
        name: current_label(tree).to_owned(),
        remote: false,
        at: None,
    }];
    for remote in [false, true] {
        for b in refs.iter().filter(|b| b.remote == remote) {
            let name = draft::short_ref(&b.reference);
            if !remote && tree.branch.as_deref() == Some(name) {
                options[0].at = b.committed_ms;
                // A fixed ref and following HEAD remain distinct if the fixed ref
                // later becomes the checked-out branch.
                let reference = Some(b.reference.as_str());
                if reference != selected && reference != highlighted {
                    continue;
                }
            }
            options.push(BaseOption {
                reference: Some(b.reference.clone()),
                name: name.into(),
                remote,
                at: b.committed_ms,
            });
        }
    }
    options.retain(|option| option.name.to_lowercase().contains(&query));
    options
}

fn base_problem(choice: &Choice, tree: &Worktree, loaded: Option<&[Base]>) -> Option<&'static str> {
    match choice.base.as_deref() {
        Some(reference)
            if loaded.is_some_and(|refs| !refs.iter().any(|r| r.reference == reference)) =>
        {
            Some("所选基础分支已不存在，请重新选择。")
        }
        None if tree.oid.is_none() => Some("当前分支暂无提交，请选择其他基础分支。"),
        _ => None,
    }
}

pub(in crate::ui) struct CheckoutPanel {
    owner: WeakEntity<App>,
    project: Project,
    tree: Worktree,
    page: Page,
    motion: PageMotion,
    content_height: Rc<Cell<Option<Pixels>>>,
    pending_focus: Option<(Option<FocusHandle>, FocusHandle)>,
    base_focus: FocusHandle,
    name_focus: FocusHandle,
    list: Option<Result<(Vec<Base>, usize), String>>,
    load_task: Option<Task<()>>,
    reload_list: bool,
    search: Entity<InputState>,
    name: Entity<InputState>,
    highlighted: BaseHighlight,
    scroll: ScrollHandle,
    _events: Vec<Subscription>,
}

impl CheckoutPanel {
    pub(super) fn matches_project(&self, app: &App) -> bool {
        app.checkout_project().is_some_and(|p| {
            p.id == self.project.id
                && p.checkout == self.project.checkout
                && p.worktree_settings == self.project.worktree_settings
        })
    }

    fn new(
        owner: WeakEntity<App>,
        project: Project,
        tree: Worktree,
        slug: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("查找分支"));
        let name = cx.new(|cx| {
            let mut i = InputState::new(w, cx).placeholder("自动");
            i.set_value(slug, w, cx);
            i
        });
        let events = vec![
            cx.subscribe_in(&search, w, |panel: &mut Self, _, e, w, cx| match e {
                InputEvent::Change => {
                    panel.highlighted = BaseHighlight::FirstMatch;
                    panel.scroll.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => panel.choose_highlighted(w, cx),
                _ => {}
            }),
            cx.subscribe_in(&name, w, |panel: &mut Self, _, e, w, cx| match e {
                InputEvent::Change if panel.page == Page::Name => {
                    let value = panel.name.read(cx).value().to_string();
                    let _ = panel.owner.update(cx, |app, cx| {
                        if app.checkout_project().map(|p| p.id) != Some(panel.project.id) {
                            return;
                        }
                        if let Some(id) = app.ensure_composer_session(w, cx) {
                            match app
                                .controller
                                .repo
                                .set_checkout_slug(id, value)
                                .and_then(|_| app.controller.refresh())
                            {
                                Ok(()) => app.catalog_changed(w, cx),
                                Err(e) => app.report(e, w, cx),
                            }
                            cx.notify();
                        }
                    });
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } if panel.page == Page::Name => {
                    let slug = panel.name.read(cx).value();
                    if slug.is_empty()
                        || panel.project.worktree_settings.named_branch(&slug).is_ok()
                    {
                        panel.page(Page::Home, w, cx);
                    }
                }
                _ => {}
            }),
        ];
        let mut panel = Self {
            owner,
            project,
            tree,
            page: Page::Home,
            motion: PageMotion::default(),
            content_height: Rc::default(),
            pending_focus: None,
            base_focus: cx.focus_handle(),
            name_focus: cx.focus_handle(),
            list: None,
            load_task: None,
            reload_list: false,
            search,
            name,
            highlighted: BaseHighlight::FirstMatch,
            scroll: ScrollHandle::new(),
            _events: events,
        };
        if panel.project.checkout.enabled {
            panel.load(cx);
        }
        panel
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.load_task.is_some() {
            self.reload_list = true;
            return;
        }
        let path = self.tree.root.clone();
        let job = cx.background_spawn(async move {
            let bases = draft::bases(&path)?;
            let dirty = worktree::browser::status_files(&path)?.len();
            anyhow::Ok((bases, dirty))
        });
        self.load_task = Some(cx.spawn(async move |weak, cx| {
            let result = job.await.map_err(|e| format!("{e:#}"));
            let _ = weak.update(cx, |p, cx| {
                p.load_task = None;
                if std::mem::take(&mut p.reload_list) && p.project.checkout.enabled {
                    p.load(cx);
                    return;
                }
                let previous = p.highlight_index(cx);
                p.list = Some(result);
                p.scroll_to_highlight(previous, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn refresh_git(&mut self, tree: Worktree, cx: &mut Context<Self>) {
        let previous = self.highlight_index(cx);
        self.tree = tree;
        self.scroll_to_highlight(previous, cx);
        if self.project.checkout.enabled {
            self.load(cx);
        }
        cx.notify();
    }

    pub(super) fn shows_tree(&self, tree: &Worktree) -> bool {
        self.tree.root == tree.root && self.tree.git_dir == tree.git_dir
    }

    fn highlight_index(&self, cx: &Context<Self>) -> Option<usize> {
        if self.page == Page::Base {
            self.highlighted.at(&self.options(cx))
        } else {
            None
        }
    }

    fn scroll_to_highlight(&self, previous: Option<usize>, cx: &Context<Self>) {
        if let Some(active) = self.highlight_index(cx)
            && Some(active) != previous
        {
            self.scroll.scroll_to_item(active);
        }
    }
    fn page(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if page == self.page {
            return;
        }
        let focus = match page {
            Page::Base => {
                self.highlighted = BaseHighlight::FirstMatch;
                self.scroll.scroll_to_item(0);
                self.search.update(cx, |i, cx| i.set_value("", w, cx));
                self.search.read(cx).focus_handle(cx)
            }
            Page::Name => self.name.read(cx).focus_handle(cx),
            Page::Home if self.page == Page::Base => self.base_focus.clone(),
            Page::Home => self.name_focus.clone(),
        };
        self.pending_focus = Some((w.focused(cx), focus));
        self.motion.navigate(self.page, page, cx);
        self.page = page;
        cx.notify();
    }
    fn change(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = self.project.id;
        let saved = self
            .owner
            .update(cx, |app, cx| {
                if app.checkout_project().map(|p| p.id) != Some(id) {
                    return false;
                }
                match app
                    .controller
                    .repo
                    .set_checkout_choice(id, choice.clone())
                    .and_then(|_| app.controller.refresh())
                {
                    Ok(()) => {
                        app.catalog_changed(w, cx);
                        cx.notify();
                        true
                    }
                    Err(e) => {
                        app.report(e, w, cx);
                        false
                    }
                }
            })
            .unwrap_or(false);
        if saved {
            if choice.enabled && !self.project.checkout.enabled {
                self.load(cx);
            }
            self.project.checkout = choice;
        }
        cx.notify();
        saved
    }
    fn options(&self, cx: &Context<Self>) -> Vec<BaseOption> {
        let Some(Ok((refs, _))) = &self.list else {
            return Vec::new();
        };
        base_options(
            &self.tree,
            refs,
            self.project.checkout.base.as_deref(),
            self.highlighted.reference(),
            &self.search.read(cx).value(),
        )
    }
    fn select_base(&mut self, base: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        if self.change(
            Choice {
                enabled: true,
                base,
            },
            w,
            cx,
        ) {
            self.page(Page::Home, w, cx);
        }
    }
    fn choose_highlighted(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Base {
            let options = self.options(cx);
            if let Some(index) = self.highlighted.at(&options) {
                self.select_base(options[index].reference.clone(), w, cx);
            }
        }
    }
    fn header(&self, title: &'static str, live: bool, cx: &Context<Self>) -> Div {
        div()
            .h(px(32.))
            .flex()
            .items_center()
            .child(
                Button::new("checkout-back")
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .size(px(28.))
                    .disabled(!live)
                    .tab_stop(live)
                    .accessibility_label("返回")
                    .child(
                        app_icon("icons/hugeicons/arrow-left.svg").size(crate::ui::tokens::ICON_MD),
                    )
                    .on_click(cx.listener(|p, _, w, cx| p.page(Page::Home, w, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .text_center()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(div().w(px(28.)))
    }
    fn home(&self, live: bool, cx: &Context<Self>) -> Div {
        let choice = &self.project.checkout;
        let mut modes = div()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(cx.theme().secondary);
        for (enabled, title, icon) in [
            (false, "本地", "icons/hugeicons/folder.svg"),
            (true, "新 worktree", "icons/hugeicons/git-fork.svg"),
        ] {
            modes = modes.child(
                Button::new(title)
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .disabled(!live)
                    .tab_stop(live)
                    .flex_1()
                    .h(tokens::CONTROL_SM)
                    .rounded(tokens::RADIUS_MD)
                    .when(enabled == choice.enabled, |b| b.bg(cx.theme().popover))
                    .child(
                        tokens::button_row(tokens::TEXT_BODY, tokens::BAR_GAP)
                            .child(app_icon(icon).size(tokens::ICON_SM))
                            .child(title),
                    )
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.change(
                            Choice {
                                enabled,
                                base: p.project.checkout.base.clone(),
                            },
                            w,
                            cx,
                        );
                    })),
            );
        }
        let mut body = div().flex().flex_col().child(modes);
        if !choice.enabled {
            let icon = if self.tree.branch.is_some() {
                "icons/hugeicons/git-branch.svg"
            } else {
                "icons/hugeicons/git-commit.svg"
            };
            let working = format!("在项目文件夹里的 {} 上工作", current_label(&self.tree));
            let location = div()
                .px(px(6.))
                .pt(px(10.))
                .flex()
                .items_center()
                .gap(px(7.))
                .child(
                    app_icon(icon)
                        .size(crate::ui::tokens::ICON_SM)
                        .flex_shrink_0()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().min_w_0().text_size(px(13.)).child(working));
            let hint = div().px(px(6.)).pt(px(6.)).pb(px(3.)).text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child("这个项目的其他会话共用这些文件。选择新 worktree 后，会话将拥有自己的分支和文件夹。");
            return body.child(location).child(hint);
        }
        let slug = self.name.read(cx).value();
        let refs = self
            .list
            .as_ref()
            .and_then(|list| list.as_ref().ok())
            .map(|(refs, _)| refs.as_slice());
        let problem = base_problem(choice, &self.tree, refs);
        let selected_oid = match &choice.base {
            Some(reference) => refs
                .and_then(|refs| refs.iter().find(|b| &b.reference == reference))
                .map(|b| b.oid.as_str()),
            None => self.tree.oid.as_deref(),
        };
        let base = base_label(choice, &self.tree).to_owned();
        let base_oid = selected_oid
            .and_then(|s| s.get(..7))
            .filter(|_| choice.base.is_some() || self.tree.branch.is_some());
        let name = if slug.is_empty() {
            "自动 · 按你的消息起名".into()
        } else {
            {
                let (before, after) = self.project.worktree_settings.name_frame(&slug);
                format!("{before}{slug}{after}")
            }
        };
        let base_icon = if choice
            .base
            .as_deref()
            .is_some_and(|b| b.starts_with("refs/remotes/"))
        {
            "icons/hugeicons/cloud.svg"
        } else if choice.base.is_none() && self.tree.branch.is_none() {
            "icons/hugeicons/git-commit.svg"
        } else {
            "icons/hugeicons/git-branch.svg"
        };
        let mut rows = div()
            .mt(px(6.))
            .rounded(px(8.))
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border);
        for (page, title, value) in [(Page::Base, "基于", base), (Page::Name, "分支", name)] {
            rows = rows.child(
                Button::new(title)
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .w_full()
                    .h(px(38.))
                    .pl(px(11.))
                    .pr(px(10.))
                    .rounded_none()
                    .disabled(!live)
                    .tab_stop(live)
                    .when(live, |b| {
                        b.track_focus(if page == Page::Base {
                            &self.base_focus
                        } else {
                            &self.name_focus
                        })
                    })
                    .child(
                        tokens::button_row(tokens::TEXT_BODY, px(8.))
                            .w_full()
                            .child(
                                div()
                                    .w(px(62.))
                                    .text_size(tokens::TEXT_CAPTION)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(title),
                            )
                            .when(page == Page::Base, |b| {
                                b.child(
                                    app_icon(base_icon)
                                        .size(tokens::ICON_SM)
                                        .text_color(cx.theme().muted_foreground),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(tokens::TEXT_BODY)
                                    .when(
                                        page == Page::Name
                                            && !slug.is_empty()
                                            && self
                                                .project
                                                .worktree_settings
                                                .named_branch(&slug)
                                                .is_err(),
                                        |v| v.text_color(cx.theme().danger),
                                    )
                                    .when(page == Page::Base && problem.is_some(), |v| {
                                        v.text_color(cx.theme().danger)
                                    })
                                    .child(value),
                            )
                            .when_some(base_oid.filter(|_| page == Page::Base), |row, oid| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(tokens::TEXT_CAPTION)
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(cx.theme().muted_foreground)
                                        .child(oid.to_owned()),
                                )
                            })
                            .child(
                                app_icon("icons/hugeicons/arrow-right.svg").size(tokens::ICON_SM),
                            ),
                    )
                    .on_click(cx.listener(move |p, _, w, cx| p.page(page, w, cx))),
            );
            if page == Page::Base {
                rows = rows.child(div().h(px(1.)).bg(cx.theme().border));
            }
        }
        body = body.child(rows);
        if let Some(problem) = problem {
            body = body.child(
                div()
                    .px(px(6.))
                    .pt(px(9.))
                    .text_size(px(12.))
                    .text_color(cx.theme().danger)
                    .child(problem),
            );
        }
        if let Some(Ok((_, dirty))) = &self.list
            && *dirty > 0
        {
            body = body.child(
                div()
                    .px(px(6.))
                    .pt(px(9.))
                    .pb(px(3.))
                    .text_size(px(12.))
                    .text_color(cx.theme().warning)
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .child(
                        app_icon("icons/hugeicons/alert.svg")
                            .size(crate::ui::tokens::ICON_SM)
                            .mt(px(1.))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(format!("{dirty} 个未提交的改动留在项目文件夹里。")),
                    ),
            );
        }
        body
    }

    fn page_body(&self, page: Page, live: bool, cx: &Context<Self>) -> Div {
        match page {
            Page::Home => self.home(live, cx),
            Page::Name => {
                let slug = self.name.read(cx).value();
                let invalid =
                    !slug.is_empty() && self.project.worktree_settings.named_branch(&slug).is_err();
                let (before, after) = self.project.worktree_settings.name_frame(&slug);
                let affix = |s: String| {
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground)
                        .text_size(px(12.))
                        .child(s)
                };
                let example = self
                    .project
                    .worktree_settings
                    .named_branch("fix-rss-feed-dates")
                    .unwrap_or_default();
                div()
                    .child(self.header("分支名", live, cx))
                    .child(
                        Input::new(&self.name)
                            .focus_ring(false)
                            .disabled(!live)
                            .aria_label("分支名")
                            .when(!before.is_empty(), |i| i.prefix(affix(before)))
                            .when(!slug.is_empty() && !after.is_empty(), |i| {
                                i.suffix(affix(after))
                            }),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(8.))
                            .text_size(px(12.))
                            .text_color(if invalid {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(if invalid {
                                "Git 不接受这个分支名。".to_owned()
                            } else {
                                format!("留空时按第一条消息起名，例如 {example}。")
                            }),
                    )
            }
            Page::Base => {
                let mut body = div().child(self.header("基于", live, cx)).child(
                    div()
                        .h(px(32.))
                        .mb(px(4.))
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            Input::new(&self.search)
                                .focus_ring(false)
                                .disabled(!live)
                                .aria_label("查找分支")
                                .appearance(false)
                                .bordered(false)
                                .w_full()
                                .prefix(
                                    app_icon("icons/hugeicons/search.svg")
                                        .size(px(14.))
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        ),
                );
                match &self.list {
                    None => body = body.child(div().p_2().child("正在读取分支…")),
                    Some(Err(e)) => {
                        body = body
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(cx.theme().danger)
                                    .child(e.clone()),
                            )
                            .child(
                                Button::new("reload-bases")
                                    .focus_ring(false)
                                    .small()
                                    .disabled(!live || self.load_task.is_some())
                                    .tab_stop(live)
                                    .label("重试")
                                    .on_click(cx.listener(|p, _, _, cx| p.load(cx))),
                            )
                    }
                    Some(Ok(_)) => {
                        let options = self.options(cx);
                        let highlighted = self.highlighted.at(&options);
                        let mut rows = div()
                            .id("checkout-bases")
                            .max_h(px(288.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll);
                        if options.is_empty() {
                            rows = rows.child(div().p_2().text_center().text_size(px(13.)).child(
                                format!("没有匹配“{}”的分支", self.search.read(cx).value().trim()),
                            ));
                        }
                        let mut group = None;
                        for (i, option) in options.into_iter().enumerate() {
                            let selected = option.reference == self.project.checkout.base;
                            let first = group != Some(option.remote);
                            group = Some(option.remote);
                            let wrap = div().when(first, |v| {
                                v.child(
                                    div()
                                        .px(px(8.))
                                        .py(px(4.))
                                        .text_size(px(11.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if option.remote { "远程" } else { "本地" }),
                                )
                            });
                            let icon = if option.remote {
                                "icons/hugeicons/cloud.svg"
                            } else if option.reference.is_none() && self.tree.branch.is_none() {
                                "icons/hugeicons/git-commit.svg"
                            } else {
                                "icons/hugeicons/git-branch.svg"
                            };
                            let id = format!(
                                "checkout-base-{}",
                                option.reference.as_deref().unwrap_or("HEAD")
                            );
                            let row = Button::new(SharedString::from(id))
                                .focus_ring(false)
                                .ghost()
                                .compact()
                                .disabled(!live)
                                .tab_stop(live)
                                .w_full()
                                .h(tokens::CONTROL_MD)
                                .toggled(selected)
                                .when(Some(i) == highlighted, |b| b.bg(cx.theme().secondary))
                                .child(app_icon(icon).size(tokens::ICON_SM))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(tokens::TEXT_BODY)
                                        .child(option.name),
                                )
                                .when(option.reference.is_none(), |b| {
                                    b.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child("当前"),
                                    )
                                })
                                .when_some(option.at.filter(|t| *t != 0), |b, t| {
                                    b.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(relative_time(t)),
                                    )
                                })
                                .when(selected, |b| {
                                    b.child(
                                        app_icon("icons/hugeicons/check.svg")
                                            .size(crate::ui::tokens::ICON_SM),
                                    )
                                })
                                .on_click(cx.listener(move |p, _, w, cx| {
                                    p.select_base(option.reference.clone(), w, cx)
                                }));
                            rows = rows.child(wrap.child(row));
                        }
                        body = body.child(rows);
                    }
                }
                body
            }
        }
    }
}

impl Render for CheckoutPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = self.motion.frame(self.content_height.get(), w, cx);
        let measured = self.content_height.clone();
        let focus = Cell::new(self.pending_focus.take());
        let owner = self.owner.clone();
        let panel_id = cx.entity_id();
        let page = self.page;
        let pages = div()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when_some(frame.height, |pages, height| pages.h(height))
            .when_some(frame.outgoing, |pages, (page, pose)| {
                pages
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(pose.x))
                            .w_full()
                            .opacity(pose.opacity)
                            .child(self.page_body(page, false, cx)),
                    )
                    // Cover the outgoing hitboxes while letting the incoming page take clicks.
                    .child(div().absolute().inset_0().occlude())
            })
            .child(
                div()
                    .relative()
                    .left(px(frame.incoming.x))
                    .w_full()
                    .flex_shrink_0()
                    .opacity(frame.incoming.opacity)
                    .child(self.page_body(page, true, cx)),
            )
            .on_children_prepainted(move |children, w, cx| {
                if let Some(incoming) = children.last()
                    && measured.replace(Some(incoming.size.height)) != Some(incoming.size.height)
                    && !cx.reduce_motion()
                {
                    w.request_animation_frame();
                }
                if let Some((previous, target)) = focus.take() {
                    let owner = owner.clone();
                    w.defer(cx, move |w, cx| {
                        let current = owner.upgrade().is_some_and(|app| {
                            app.read(cx).checkout_panel.as_ref().is_some_and(|panel| {
                                panel.entity_id() == panel_id && panel.read(cx).page == page
                            })
                        });
                        if current && w.focused(cx) == previous {
                            w.focus(&target, cx);
                        }
                    });
                }
            });
        div()
            .w(px(340.))
            .max_w(w.viewport_size().width - px(16.))
            .p(px(6.))
            .capture_key_down(cx.listener(|p, e: &KeyDownEvent, w, cx| {
                if p.page == Page::Home || e.keystroke.modifiers.modified() {
                    return;
                }
                let field = if p.page == Page::Base {
                    &p.search
                } else {
                    &p.name
                };
                if field.update(cx, |i, cx| i.marked_text_range(w, cx).is_some()) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => p.page(Page::Home, w, cx),
                    key @ ("up" | "down") if p.page == Page::Base => {
                        let options = p.options(cx);
                        let n = options.len();
                        if n == 0 {
                            return;
                        }
                        let next = match (key, p.highlighted.at(&options)) {
                            ("up", Some(index)) => (index + n - 1) % n,
                            ("up", None) => n - 1,
                            (_, Some(index)) => (index + 1) % n,
                            (_, None) => 0,
                        };
                        p.highlighted = options[next]
                            .reference
                            .clone()
                            .map_or(BaseHighlight::Current, BaseHighlight::Reference);
                        p.scroll_to_highlight(None, cx);
                        cx.notify();
                    }
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
            }))
            .child(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::{Base, BaseHighlight, Choice, Worktree, base_options, base_problem};
    use std::path::PathBuf;

    fn tree(branch: &str) -> Worktree {
        Worktree {
            root: PathBuf::from("/project"),
            git_dir: PathBuf::from("/project/.git"),
            branch: Some(branch.into()),
            head: branch.into(),
            local_branches: vec![],
            oid: Some("0123456789".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            conflicts: 0,
            operation: None,
            operation_step: None,
            linked: false,
        }
    }

    fn reference(name: &str) -> Base {
        Base {
            reference: name.into(),
            remote: name.starts_with("refs/remotes/"),
            committed_ms: Some(1000),
            oid: "0123456789".into(),
        }
    }

    #[test]
    fn refresh_keeps_the_highlight_on_the_fixed_ref_when_head_moves_or_refs_reorder() {
        let release = "refs/heads/release";
        let remote = "refs/remotes/origin/release";
        let refs = [
            reference(remote),
            reference(release),
            reference("refs/heads/main"),
        ];
        let focused = BaseHighlight::Reference(release.into());
        let before = base_options(&tree("main"), &refs, None, focused.reference(), "");
        let after = base_options(
            &tree("release"),
            &refs,
            None,
            focused.reference(),
            " RELEASE ",
        );
        assert_eq!(focused.at(&before), Some(1));
        assert_eq!(
            after
                .iter()
                .map(|o| o.reference.as_deref())
                .collect::<Vec<_>>(),
            [None, Some(release), Some(remote)]
        );
        assert_eq!(focused.at(&after), Some(1));
        assert_eq!(BaseHighlight::Current.at(&after), Some(0));
        let reordered = base_options(
            &tree("release"),
            &[reference("refs/heads/new"), reference(release)],
            Some(release),
            None,
            "",
        );
        assert_eq!(focused.at(&reordered), Some(2));
        let only_head = base_options(&tree("test"), &[], Some(release), focused.reference(), "");
        assert_eq!(focused.at(&only_head), None);
        assert_eq!(BaseHighlight::FirstMatch.at(&only_head), Some(0));
    }

    #[test]
    fn missing_base_requires_a_successful_ref_read_and_does_not_confuse_a_remote_with_head() {
        let mut current = tree("release");
        let selected = Choice {
            enabled: true,
            base: Some("refs/remotes/origin/release".into()),
        };
        let local = [reference("refs/heads/release")];
        assert!(base_problem(&selected, &current, None).is_none());
        assert!(base_problem(&selected, &current, Some(&local)).is_some());
        let matching = [reference("refs/remotes/origin/release")];
        current.oid = None;
        assert!(base_problem(&selected, &current, Some(&matching)).is_none());
        assert!(base_problem(&Choice::default(), &current, Some(&matching)).is_some());
    }
}
