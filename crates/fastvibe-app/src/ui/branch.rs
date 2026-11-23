//! Branch status and picker anchored to the composer of the originating pane.
use super::environment::{bar_button, environment_label};
use super::*;
use fastvibe_app::controller::GitActivity;
use fastvibe_core::worktree::{
    actions::Revision,
    browser::{Change, Preview},
    sync::{self, PushTarget, Status},
};
use gpui_kit::component::{menu::PopupMenu, popover::Popover};
use std::rc::Rc;
mod panel;
mod pull_request;
mod status;

#[derive(Clone)]
enum Operation {
    Checkout {
        branch: String,
        create: bool,
        revision: Revision,
    },
    Fetch(String),
    Pull(String, String),
    Push(String, PushTarget),
}
impl Operation {
    fn run(self, root: &Path) -> anyhow::Result<()> {
        match self {
            Self::Checkout {
                branch,
                create,
                revision,
            } => sync::checkout(root, &branch, create, &revision),
            Self::Fetch(remote) => sync::fetch(root, &remote),
            Self::Pull(branch, upstream) => sync::pull(root, &branch, &upstream),
            Self::Push(branch, target) => sync::push_to(root, &branch, &target),
        }
    }
    fn activity(&self) -> GitActivity {
        match self {
            Self::Checkout { create: true, .. } => GitActivity::Create,
            Self::Checkout { .. } => GitActivity::Checkout,
            Self::Fetch(_) => GitActivity::Fetch,
            Self::Pull(..) => GitActivity::Pull,
            Self::Push(_, t) if t.publish => GitActivity::Publish,
            Self::Push(..) => GitActivity::Push,
        }
    }
    fn label(&self) -> &'static str {
        self.activity().label()
    }
}
enum Page {
    Status,
    Search,
    Name,
    PushConfirmation(String, PushTarget),
}
pub(super) struct BranchPanel {
    owner: WeakEntity<App>,
    cwd: PathBuf,
    project: Option<Uuid>,
    session: Option<Uuid>,
    status: Option<Result<Option<Rc<Status>>, String>>,
    fetching_status: bool,
    refresh_again: bool,
    pull_requests: Entity<panes::PullRequests>,
    pr_elapsed: Option<Task<()>>,
    page: Page,
    focus_on_load: bool,
    input: Entity<InputState>,
    _input_events: Subscription,
    highlighted: usize,
    scroll: ScrollHandle,
    show_all_commits: bool,
    status_focus: FocusHandle,
    status_scroll: ScrollHandle,
    expanded: HashSet<String>,
    details: HashMap<String, Option<Result<sync::CommitDetails, String>>>,
    copied: Option<(String, std::time::Instant)>,
    commit_menu: Option<(Point<Pixels>, Entity<PopupMenu>)>,
    warm_commit: Option<String>,
    hover_cooldown: Option<Task<()>>,
    patch_request: u64,
    operation: Option<&'static str>,
}
impl App {
    pub(super) fn branch_button(&self, width: Pixels, cx: &Context<Self>) -> AnyElement {
        let compact = width < px(480.);
        let tree = self.current_worktree();
        use fastvibe_core::worktree::draft::Availability;
        let existing = self.active_checkout_availability();
        let title = match existing {
            Some(Availability::Missing) => "工作树待恢复",
            Some(Availability::BranchGone) => "工作树分支不存在",
            _ => match self.worktree_result() {
                Some(Ok(Some(tree))) => panel::head_name(tree),
                Some(Ok(None)) => "非 Git 目录",
                Some(Err(_)) => "Git 不可用",
                None => "分支",
            },
        };
        let available = self.working_directory().is_some()
            && !matches!(
                existing,
                Some(Availability::Missing | Availability::BranchGone)
            );
        let activity = tree.and_then(|t| self.controller.git_activity(&t.root));
        let writing = activity.is_some_and(|op| op != GitActivity::Fetch);
        let chip = panel::branch_label(tree, title, compact, writing, cx);
        let mut description = format!("查看分支状态 · {title}");
        if let Some(info) = tree {
            if let Some(op) = activity {
                description.push_str(&format!(" · 正在{}", op.label()));
            } else if info.upstream.is_none() && info.oid.is_some() && info.branch.is_some() {
                description.push_str(" · 未发布");
            }
            if info.ahead > 0 {
                description.push_str(&format!(" · 领先 {}", info.ahead));
            }
            if info.behind > 0 {
                description.push_str(&format!(" · 落后 {}", info.behind));
            }
            if info.conflicts > 0 {
                description.push_str(&format!(" · {} 个冲突", info.conflicts));
            }
        }
        let button = bar_button("composer-branch", "查看分支状态", compact, cx)
            .max_w_full()
            .accessibility_label(description)
            .tooltip(format!(
                "{title} · Option / Alt 点击或按 Alt+Enter 切换分支"
            ))
            .disabled(!available)
            .child(chip);
        if !available {
            return button.into_any_element();
        }
        let owner = cx.weak_entity();
        let key_owner = owner.clone();
        let panel = self.branch_panel.clone();
        let wrapper = div()
            .min_w_0()
            .key_context(WORKSPACE_CONTROLS)
            .capture_key_down(move |event, w, cx| {
                if event.keystroke.modifiers.alt
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    let _ = key_owner.update(cx, |app, cx| app.open_branch_panel(true, w, cx));
                    w.prevent_default();
                    cx.stop_propagation();
                }
            });
        wrapper
            .child(
                Popover::new("branch-status")
                    .trigger_style(StyleRefinement::default().min_w_0().max_w_full())
                    .anchor(Anchor::BottomLeft)
                    .offset(px(8.))
                    .open(panel.is_some())
                    .trigger(button)
                    .on_open_change(move |open, w, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            if *open {
                                app.open_branch_panel(w.modifiers().alt, w, cx)
                            } else {
                                app.branch_panel = None;
                                cx.notify();
                            }
                        });
                    })
                    .content(move |_, _, _| div().children(panel.clone())),
            )
            .into_any_element()
    }
    pub(in crate::ui) fn open_branch_panel(
        &mut self,
        select: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cwd) = self.working_directory().map(Path::to_owned) else {
            return;
        };
        let owner = cx.weak_entity();
        let panel = cx.new(|cx| BranchPanel::new(self, owner, cwd, select, w, cx));
        self.branch_panel = Some(panel);
        cx.notify();
    }
    pub(in crate::ui) fn notify_branch_activity(&self, cx: &mut Context<Self>) {
        if let Some(panel) = &self.branch_panel {
            panel.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    pub(super) fn refresh_branch_activity(
        &self,
        directory: &Path,
        changed_refs: bool,
        pull_request: bool,
        cx: &mut Context<Self>,
    ) {
        let visible = std::iter::once(self)
            .chain(self.panes.peers().map(|pane| pane.read(cx)))
            .filter(|pane| pane.working_directory() == Some(directory))
            .collect::<Vec<_>>();
        let roots = if pull_request {
            visible
                .iter()
                .filter_map(|pane| pane.current_worktree().map(|tree| tree.root.clone()))
                .collect::<HashSet<_>>()
        } else {
            HashSet::new()
        };
        if changed_refs {
            let panels = visible
                .iter()
                .filter_map(|pane| pane.branch_panel.clone())
                .collect::<Vec<_>>();
            for panel in panels {
                panel.update(cx, |panel, cx| panel.refresh(cx));
            }
        }
        if !roots.is_empty() {
            self.panes.pull_requests.update(cx, |store, cx| {
                for root in roots {
                    store.refresh_directory(&root, cx);
                }
            });
        }
    }

    fn run_branch_operation(
        &mut self,
        root: PathBuf,
        op: Operation,
        panel: WeakEntity<BranchPanel>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lease = match self.controller.begin_git_operation(&root, op.activity()) {
            Ok(guard) => guard,
            Err(error) => {
                let _ = panel.update(cx, |p, cx| {
                    p.operation = None;
                    cx.notify();
                });
                self.report(error, w, cx);
                return;
            }
        };
        let host = self.panes.host().unwrap_or_else(|| cx.weak_entity());
        w.defer(cx, move |_, cx| {
            let _ = host.update(cx, |app, cx| {
                app.notify_branch_activity(cx);
                for pane in app.panes.peers() {
                    pane.update(cx, |app, cx| app.notify_branch_activity(cx));
                }
            });
        });
        let checkout = matches!(op, Operation::Checkout { .. });
        let name = op.label();
        let host = self.panes.host().unwrap_or_else(|| cx.weak_entity());
        let job = cx.background_executor().spawn(async move {
            let _guard = lease;
            op.run(&root)
        });
        cx.spawn_in(w, async move |owner, cx| {
            let result = job.await;
            let _ = panel.update(cx, |p, cx| {
                p.operation = None;
                cx.notify();
            });
            if checkout && result.is_ok() {
                let _ = owner.update(cx, |a, cx| {
                    if a.branch_panel
                        .as_ref()
                        .is_some_and(|p| p.downgrade() == panel)
                    {
                        a.branch_panel = None;
                        cx.notify();
                    }
                });
            }
            let _ = host.update_in(cx, |host, w, cx| {
                match result {
                    Ok(()) => w.push_notification(Notification::success(format!("{name}完成")), cx),
                    Err(e) => host.report(format!("{name}失败。{e:#}"), w, cx),
                }
                host.worktrees_changed(w, cx);
            });
        })
        .detach();
        cx.notify();
    }
}

impl BranchPanel {
    fn new(
        app: &App,
        owner: WeakEntity<App>,
        cwd: PathBuf,
        select: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("搜索或创建分支"));
        let events = cx.subscribe_in(&input, w, |p, _, event, w, cx| match event {
            InputEvent::Change => {
                p.highlighted = 0;
                p.scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } => p.submit_name_or_selection(w, cx),
            _ => {}
        });
        let pull_requests = app.panes.pull_requests.clone();
        cx.observe(&pull_requests, |p, _, cx| {
            p.sync_pr_elapsed(cx);
            cx.notify();
        })
        .detach();
        let mut this = Self {
            owner,
            cwd,
            project: app.controller.snapshot.active_project,
            session: app.controller.snapshot.active_session,
            input,
            _input_events: events,
            status: None,
            fetching_status: false,
            refresh_again: false,
            pull_requests,
            pr_elapsed: None,
            page: if select { Page::Search } else { Page::Status },
            focus_on_load: true,
            highlighted: 0,
            scroll: ScrollHandle::new(),
            show_all_commits: false,
            status_focus: cx.focus_handle(),
            status_scroll: ScrollHandle::new(),
            expanded: HashSet::new(),
            details: HashMap::new(),
            copied: None,
            commit_menu: None,
            warm_commit: None,
            hover_cooldown: None,
            patch_request: 0,
            operation: None,
        };
        this.refresh(cx);
        this
    }
    pub(super) fn matches(&self, app: &App) -> bool {
        app.working_directory() == Some(self.cwd.as_path())
            && app.controller.snapshot.active_session == self.session
            && app.controller.snapshot.active_project == self.project
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.fetching_status {
            self.refresh_again = true;
            return;
        }
        self.fetching_status = true;
        let cwd = self.cwd.clone();
        let job = cx
            .background_executor()
            .spawn(async move { sync::status(&cwd).map_err(|e| format!("{e:#}")) });
        cx.spawn(async move |this, cx| {
            let status = job.await;
            let _ = this.update(cx, |p, cx| {
                p.fetching_status = false;
                p.status = Some(status.map(|o| o.map(Rc::new)));
                p.sync_pr_elapsed(cx);
                if std::mem::take(&mut p.refresh_again) {
                    p.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn busy(&self, cx: &Context<Self>) -> Option<&'static str> {
        self.operation.or_else(|| {
            let owner = self.owner.upgrade()?;
            let root = self.data()?;
            owner
                .read(cx)
                .controller
                .git_activity(&root.tree.root)
                .map(GitActivity::label)
        })
    }
    fn data(&self) -> Option<Rc<Status>> {
        self.status.as_ref()?.as_ref().ok()?.clone()
    }
    fn with_owner(
        &self,
        close: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut App, &mut Window, &mut Context<App>) + 'static,
    ) {
        let cwd = self.cwd.clone();
        let (project, session) = (self.project, self.session);
        let owner = self.owner.clone();
        let id = cx.entity_id();
        w.defer(cx, move |w, cx| {
            let _ = owner.update(cx, |app, cx| {
                if app.controller.snapshot.active_project != project
                    || app.controller.snapshot.active_session != session
                    || app.working_directory() != Some(cwd.as_path())
                    || app
                        .branch_panel
                        .as_ref()
                        .is_none_or(|p| p.entity_id() != id)
                {
                    return;
                }
                if close {
                    app.branch_panel = None;
                    cx.notify();
                }
                action(app, w, cx)
            });
        });
    }
    fn run(&mut self, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.data() else { return };
        if self.busy(cx).is_some() {
            return;
        }
        let root = status.tree.root.clone();
        let panel = cx.weak_entity();
        self.operation = Some(op.label());
        self.with_owner(false, w, cx, move |app, w, cx| {
            app.run_branch_operation(root, op, panel, w, cx)
        });
        cx.notify();
    }
    fn focus_input(&self, w: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.clone();
        w.defer(cx, move |w, cx| {
            input.update(cx, |input, cx| input.focus(w, cx))
        });
    }
    fn search(&mut self, name: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.page = if name { Page::Name } else { Page::Search };
        self.highlighted = 0;
        self.input.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.set_placeholder(
                if name {
                    "新分支名称"
                } else {
                    "搜索或创建分支"
                },
                w,
                cx,
            )
        });
        self.focus_input(w, cx);
        cx.notify();
    }
    fn select_branch(&mut self, name: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.data() else { return };
        if status.tree.branch.as_ref() == Some(&name) {
            self.with_owner(true, w, cx, |_, _, _| {});
            return;
        }
        if let Some(path) = status
            .branches
            .iter()
            .find(|b| b.name == name)
            .and_then(|b| b.worktree.clone())
        {
            self.with_owner(true, w, cx, move |app, w, cx| {
                let id = app
                    .controller
                    .snapshot
                    .sessions
                    .iter()
                    .filter(|s| !s.archived && s.working_directory == path)
                    .max_by_key(|s| s.updated_ms)
                    .map(|s| s.id);
                if let Some(id) = id {
                    app.select_session(id, w, cx)
                } else {
                    w.push_notification(
                        Notification::info(format!("分支 {name} 已在 {} 检出", path.display())),
                        cx,
                    );
                }
            });
        } else {
            self.run(
                Operation::Checkout {
                    branch: name,
                    create: false,
                    revision: status.changes.revision.clone(),
                },
                w,
                cx,
            );
        }
    }
    fn changes(&self, change: Option<Change>, w: &mut Window, cx: &mut Context<Self>) {
        self.with_owner(true, w, cx, move |app, w, cx| {
            if app.ensure_composer_session(w, cx).is_some() {
                app.show_git_changes(change, cx);
            }
        });
    }
    fn load_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        if self.details.contains_key(oid) {
            return;
        }
        let Some(status) = self.data() else { return };
        let root = status.tree.root.clone();
        let oid = oid.to_owned();
        self.details.insert(oid.clone(), None);
        let lookup = oid.clone();
        let job = cx.background_executor().spawn(async move {
            sync::commit_details(&root, &lookup).map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |panel, cx| {
            let details = job.await;
            let _ = panel.update(cx, |p, cx| {
                p.details.insert(oid, Some(details));
                cx.notify();
            });
        })
        .detach();
    }
    fn toggle_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(oid) {
            self.expanded.insert(oid.to_owned());
            if matches!(self.details.get(oid), Some(Some(Err(_)))) {
                self.details.remove(oid);
            }
            self.load_commit(oid, cx);
        }
        cx.notify();
    }
    fn copy_message(&self, oid: &str, subject: &str, cx: &mut Context<Self>) {
        if let Some(Some(Ok(details))) = self.details.get(oid) {
            cx.write_to_clipboard(ClipboardItem::new_string(details.body.clone()));
            return;
        }
        let Some(status) = self.data() else {
            return;
        };
        let root = status.tree.root.clone();
        let id = oid.to_owned();
        let fallback = subject.to_owned();
        let job = cx.background_executor().spawn(async move {
            sync::commit_details(&root, &id)
                .map(|d| d.body)
                .unwrap_or(fallback)
        });
        cx.spawn(async move |_, cx| {
            let msg = job.await;
            cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(msg)));
        })
        .detach();
    }
    fn copy_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(oid.to_owned()));
        let stamp = std::time::Instant::now();
        self.copied = Some((oid.to_owned(), stamp));
        cx.notify();
        cx.spawn(async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = panel.update(cx, |p, cx| {
                if p.copied.as_ref().is_some_and(|(_, at)| *at == stamp) {
                    p.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn open_patch(
        &mut self,
        oid: String,
        file: sync::CommittedFile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(status) = self.data() else { return };
        self.patch_request += 1;
        let request = self.patch_request;
        let root = status.tree.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { (sync::commit_patch(&root, &oid, &file), file, oid) });
        cx.spawn_in(w, async move |panel, cx| {
            let (result, file, oid) = job.await;
            let _ = panel.update_in(cx, |p, w, cx| {
                if p.patch_request != request
                    || !matches!(p.page, Page::Status)
                    || !p.expanded.contains(&oid)
                {
                    return;
                }
                let patch = match result {
                    Ok(Preview::Text { value, truncated }) => {
                        if truncated {
                            w.push_notification(
                                Notification::info("补丁过大，仅预览前 128 KiB"),
                                cx,
                            );
                        }
                        value
                    }
                    Ok(_) => {
                        w.push_notification(Notification::info("二进制文件没有文本差异"), cx);
                        return;
                    }
                    Err(error) => {
                        w.push_notification(Notification::error(error.to_string()), cx);
                        return;
                    }
                };
                use fastvibe_core::harness::model::{FileChange, FileChangeKind};
                let path = file.path.display().to_string();
                let kind = match file.status {
                    'A' => FileChangeKind::Add,
                    'D' => FileChangeKind::Delete,
                    'R' => FileChangeKind::Move,
                    _ => FileChangeKind::Update,
                };
                let change = FileChange {
                    kind,
                    path: path.clone(),
                    old_path: file.previous.map(|p| p.display().to_string()),
                    diff: Some(patch),
                    before: None,
                    after: None,
                };
                p.with_owner(true, w, cx, move |app, w, cx| {
                    if app.ensure_composer_session(w, cx).is_some() {
                        app.review_file(
                            fastvibe_app::presentation::ReviewedFile {
                                path,
                                changes: vec![change],
                                unnamed: false,
                            },
                            cx,
                        );
                    }
                });
            });
        })
        .detach();
    }
}
