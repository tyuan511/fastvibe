//! Composer environment controls. Git queries and switches run off the UI thread.
use super::*;
use gpui_kit::component::FocusableExt;
mod cache;
pub(super) mod checkout;
mod context;
mod plan_usage;
mod projects;
pub(super) use plan_usage::PlanUsage;
pub(super) mod setup;
mod speed;
mod worktree_settings;
pub(super) mod worktree_tag;
use fastvibe_core::worktree::{
    self, Worktree,
    draft::{Availability, Checkout},
    github::PullRequestTarget,
    watch::{CheckoutFolder, MetadataWatch},
};
pub(super) use projects::ProjectPanel;

pub(super) struct WorktreeSnapshot {
    cwd: PathBuf,
    result: Result<Option<Worktree>, String>,
    project: Option<Uuid>,
    github_repository: Option<SharedString>,
    pull_request_target: Option<PullRequestTarget>,
    checkout: Option<Checkout>,
    availability: Option<Availability>,
    watch: Option<GitWatchTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct GitWatchTarget {
    git_dir: Option<PathBuf>,
    folder: Option<CheckoutFolder>,
}

impl GitWatchTarget {
    pub(super) fn open(&self) -> anyhow::Result<MetadataWatch> {
        MetadataWatch::open_target(self.git_dir.as_deref(), self.folder.as_ref())
    }
}

impl App {
    pub(super) fn working_directory(&self) -> Option<&Path> {
        self.controller
            .active()
            .map(|s| s.working_directory.as_path())
            .or_else(|| {
                let snapshot = &self.controller.snapshot;
                snapshot
                    .projects
                    .iter()
                    .find(|p| Some(p.id) == snapshot.active_project && !p.scratch)
                    .map(|p| p.path.as_path())
            })
    }

    pub(super) fn current_worktree(&self) -> Option<&Worktree> {
        self.worktree_result()?.as_ref().ok()?.as_ref()
    }

    pub(super) fn worktree_watch_target(&self) -> Option<&GitWatchTarget> {
        self.worktree
            .as_ref()
            .filter(|snapshot| self.working_directory() == Some(snapshot.cwd.as_path()))?
            .watch
            .as_ref()
    }

    pub(super) fn active_checkout_availability(&self) -> Option<Availability> {
        let checkout = self.controller.active()?.checkout.as_ref()?;
        let snapshot = self.worktree.as_ref()?;
        if snapshot.checkout.as_ref() == Some(checkout) {
            snapshot.availability
        } else {
            None
        }
    }

    pub(super) fn pull_request_target(&self) -> Option<&PullRequestTarget> {
        let snapshot = self.worktree.as_ref()?;
        (snapshot.project == self.controller.snapshot.active_project
            && self.working_directory() == Some(snapshot.cwd.as_path())
            && !self.switch_in_progress_here())
        .then_some(snapshot.pull_request_target.as_ref())?
    }

    pub(super) fn project_github_repository(&self) -> Option<SharedString> {
        let snapshot = self.worktree.as_ref()?;
        if snapshot.project != self.controller.snapshot.active_project
            || Some(snapshot.cwd.as_path()) != self.working_directory()
        {
            return None;
        }
        snapshot.github_repository.clone()
    }

    pub(super) fn worktree_result(&self) -> Option<&Result<Option<Worktree>, String>> {
        self.worktree
            .as_ref()
            .filter(|snapshot| self.working_directory() == Some(snapshot.cwd.as_path()))
            .map(|snapshot| &snapshot.result)
    }

    pub(super) fn switch_in_progress_here(&self) -> bool {
        self.working_directory()
            .is_some_and(|cwd| self.controller.switching_worktree(cwd))
    }

    pub(super) fn worktrees_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |host, cx| host.worktrees_changed(window, cx));
            });
            return;
        }
        self.refresh_worktree_state(window, cx);
        for peer in self.panes.peers().cloned().collect::<Vec<_>>() {
            peer.update(cx, |pane, cx| pane.refresh_worktree_state(window, cx));
        }
    }

    fn refresh_worktree_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.setup.invalidate();
        self.prompt_files
            .update(cx, |files, _| *files = Default::default());
        self.draft_chips.invalidate();
        let previous = self.working_directory().map(Path::to_owned);
        if let Err(error) = self.controller.refresh() {
            self.report(error, window, cx);
            return;
        }
        if self
            .checkout_panel
            .as_ref()
            .is_some_and(|panel| !panel.read(cx).matches_project(self))
        {
            self.checkout_panel = None;
        }
        if previous.as_deref() != self.working_directory() {
            self.worktree = None;
            self.branch_panel = None;
        }
        if self
            .branch_panel
            .as_ref()
            .is_some_and(|p| !p.read(cx).matches(self))
        {
            self.branch_panel = None;
        }
        if self.inspector_open {
            self.refresh_workbench(cx);
        }
        if let Some(panel) = &self.branch_panel {
            panel.update(cx, |p, cx| p.refresh(cx));
        }
        if !self.switch_in_progress_here() {
            self.refresh_worktree(window, cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.worktree_generation += 1;
        let generation = self.worktree_generation;
        let Some(cwd) = self.working_directory().map(Path::to_owned) else {
            return;
        };
        let project = self.controller.snapshot.active_project;
        let checkout = self
            .controller
            .active()
            .and_then(|session| session.checkout.as_ref())
            .filter(|checkout| checkout.path == cwd)
            .cloned();
        let project_path = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == project && !p.scratch)
            .map(|p| p.path.clone());
        let lookup = cx.background_executor().spawn(async move {
            let availability = checkout
                .as_ref()
                .and_then(|checkout| checkout.availability().ok());
            let result = if matches!(
                availability,
                Some(Availability::Missing | Availability::BranchGone)
            ) {
                Ok(None)
            } else {
                worktree::inspect(&cwd).map_err(|e| format!("{e:#}"))
            };
            let tree = result.as_ref().ok().and_then(Option::as_ref);
            let git_dir = tree
                .map(|tree| tree.git_dir.clone())
                .or_else(|| worktree::git_directory(&checkout.as_ref()?.source).ok());
            let folder = checkout
                .as_ref()
                .and_then(|checkout| CheckoutFolder::new(&checkout.path));
            let watch = (git_dir.is_some() || folder.is_some())
                .then_some(GitWatchTarget { git_dir, folder });
            let pull_request_target = tree.and_then(PullRequestTarget::for_worktree);
            let github_repository = project_path
                .as_deref()
                .and_then(worktree::sync::project_github_repository)
                .map(SharedString::from);
            WorktreeSnapshot {
                cwd,
                result,
                project,
                github_repository,
                pull_request_target,
                checkout,
                availability,
                watch,
            }
        });
        cx.spawn_in(window, async move |weak, cx| {
            let snapshot = lookup.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                if generation == this.worktree_generation
                    && this.working_directory() == Some(snapshot.cwd.as_path())
                    && this.controller.snapshot.active_project == project
                {
                    this.worktree = Some(snapshot);
                    if let Some(panel) = this.checkout_panel.clone() {
                        let tree = this.current_worktree().filter(|tree| {
                            let menu = panel.read(cx);
                            menu.matches_project(this) && menu.shows_tree(tree)
                        });
                        if let Some(tree) = tree.cloned() {
                            panel.update(cx, |menu, cx| menu.refresh_git(tree, cx));
                        } else {
                            this.checkout_panel = None;
                        }
                    }
                    if let Some(host) = this.panes.host() {
                        window.defer(cx, move |window, cx| {
                            let _ = host.update(cx, |host, cx| host.sync_shown_chats(window, cx));
                        });
                    } else {
                        this.sync_shown_chats(window, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn choose_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择会话工作目录".into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                if this.draft != draft {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first()
                            && let Some(session) = this.ensure_composer_session(window, cx)
                        {
                            this.set_directory(session, path, window, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => this.report(e, window, cx),
                    Err(e) => this.report(e, window, cx),
                }
            });
        })
        .detach();
    }

    fn set_directory(
        &mut self,
        session: Uuid,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session != Some(session) {
            return;
        }
        match self.controller.set_working_directory(session, path) {
            Ok(()) => {
                self.worktree = None;
                self.worktrees_changed(window, cx);
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn location_button(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let path = self.working_directory().map(Path::to_owned);
        let switching = self.switch_in_progress_here();
        let session = self
            .controller
            .active()
            .map(|s| (s.id, s.state.is_active()));
        let project = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == self.controller.snapshot.active_project);
        let scratch = project.is_some_and(|p| p.scratch);
        let project_root = if scratch {
            self.controller
                .active()
                .and_then(|s| s.scratch_directory.clone())
        } else {
            project.map(|p| p.path.clone())
        };
        let managed = self
            .controller
            .active()
            .is_some_and(|s| s.checkout.is_some());
        let label = if path != project_root && !managed {
            path.as_deref()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
        } else {
            None
        }
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "这台 Mac".into()
            } else {
                "本机".into()
            }
        });
        let app = cx.weak_entity();
        bar_button("composer-location", "工作位置", compact, cx)
            .flex_shrink_0()
            .when_some(path.as_ref(), |b, path| {
                b.accessibility_label(format!("工作位置 · {}", path.display()))
                    .tooltip(path.display().to_string())
            })
            .child(environment_label(
                "icons/hugeicons/laptop.svg",
                14.,
                (!compact).then_some(label),
            ))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                let Some(path) = path.clone() else {
                    let app = app.clone();
                    return menu.label("尚未选择工作目录").item(
                        PopupMenuItem::new("选择会话工作目录…").on_click(move |_, window, cx| {
                            let _ = app.update(cx, |this, cx| this.choose_directory(window, cx));
                        }),
                    );
                };
                let reset_root = project_root.clone().filter(|root| *root != path);
                let full_path = path.display().to_string();
                menu = menu
                    .label(full_path.clone())
                    .item(
                        PopupMenuItem::new("打开工作目录").on_click(move |_, window, cx| {
                            if path.is_dir() {
                                cx.open_with_system(&path);
                            } else {
                                window.push_notification(Notification::error("工作目录不存在"), cx);
                            }
                        }),
                    )
                    .item(
                        PopupMenuItem::new("复制完整路径").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(full_path.clone()))
                        }),
                    );
                let busy = switching || session.is_some_and(|(_, busy)| busy);
                let picker = app.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("更改会话工作目录…")
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = picker.update(cx, |this, cx| this.choose_directory(window, cx));
                        }),
                );
                if let (Some(root), Some((id, _))) = (reset_root, session) {
                    let app = app.clone();
                    menu = menu.item(
                        PopupMenuItem::new(if scratch {
                            "恢复会话初始目录"
                        } else {
                            "恢复项目根目录"
                        })
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = app
                                .update(cx, |this, cx| this.set_directory(id, &root, window, cx));
                        }),
                    );
                }
                menu
            })
    }

    fn new_chat_harness_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let current = self.picker_harness();
        let drivers = self.controller.registry.list();
        let target = cx.weak_entity();
        bar_button("composer-agent", "切换助手", false, cx)
            .accessibility_label(format!("切换助手 · {}", current.label()))
            .tooltip(current.label())
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .child(palette::harness_mark(current, tokens::ICON_SM, cx))
                    .child(div().min_w_0().truncate().child(current.label().to_owned())),
            )
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                super::composer::harness_items(menu, &drivers, &target, current)
            })
    }

    pub(super) fn environment_bar(
        &self,
        width: Pixels,
        welcome: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        // The hairline is painted outside the tray. Its content box excludes only padding.
        let available = (width - px(14.)).max(px(0.));
        let has_project = self
            .controller
            .snapshot
            .projects
            .iter()
            .any(|p| Some(p.id) == self.controller.snapshot.active_project && !p.scratch);
        let places = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .flex_shrink_0()
                    .child(self.location_button(available < px(520.), cx)),
            )
            .child(self.project_button(available < px(420.), cx))
            .when(welcome, |group| {
                group.child(div().min_w_0().child(self.new_chat_harness_button(cx)))
            })
            .when(
                (has_project || self.current_worktree().is_some())
                    && (welcome || !matches!(self.worktree_result(), Some(Ok(None)))),
                |group| {
                    if welcome
                        && let (Some(project), Some(tree)) =
                            (self.checkout_project(), self.current_worktree())
                        && (tree.oid.is_some() || project.checkout.enabled)
                    {
                        group.child(self.checkout_button(project, tree, cx))
                    } else if welcome
                        && self.worktree_result().is_some()
                        && let Some(p) = self.checkout_project().filter(|p| p.checkout.enabled)
                    {
                        let id = p.id;
                        let owner = cx.weak_entity();
                        group.child(
                            bar_button(
                                "checkout-unavailable",
                                "工作树不可用",
                                available < px(480.),
                                cx,
                            )
                            .child(environment_label(
                                "icons/hugeicons/git-fork.svg",
                                14.,
                                (available >= px(480.)).then(|| "工作树不可用".into()),
                            ))
                            .dropdown_menu_with_anchor(
                                Anchor::BottomRight,
                                move |menu, _, _| {
                                    let owner = owner.clone();
                                    menu.item(PopupMenuItem::new("改用本地文件夹").on_click(
                                        move |_, w, cx| {
                                            let _ = owner.update(cx, |app, cx| {
                                                if app.checkout_project().map(|p| p.id) != Some(id)
                                                {
                                                    return;
                                                }
                                                match app
                                                    .controller
                                                    .repo
                                                    .set_checkout_choice(id, Default::default())
                                                    .and_then(|_| app.controller.refresh())
                                                {
                                                    Ok(()) => app.catalog_changed(w, cx),
                                                    Err(e) => app.report(e, w, cx),
                                                }
                                                cx.notify();
                                            });
                                        },
                                    ))
                                },
                            ),
                        )
                    } else {
                        group.child(self.branch_button(available, cx))
                    }
                },
            );
        let end = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .when(!welcome && available >= px(380.), |row| {
                row.children(self.speed_button(cx))
            })
            .when(!welcome, |row| {
                row.children(self.cache_button(available < px(480.), cx))
            })
            .child(self.context_meter(available < px(440.), cx));
        div()
            .key_context(WORKSPACE_CONTROLS)
            .flex()
            .h(px(26.))
            .pl(px(6.))
            .pr(px(8.))
            .w_full()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .when(welcome || available >= px(300.), |r| r.child(places))
            .child(end)
    }
}

pub(super) fn bar_button(
    id: &'static str,
    name: &'static str,
    compact: bool,
    cx: &gpui_kit::App,
) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .xsmall()
        .compact()
        .h(tokens::CONTROL_XS)
        .pl(px(7.))
        .pr(px(if compact { 7. } else { 9. }))
        .rounded_full()
        .min_w_0()
        .flex_shrink(1.)
        .max_w(if compact { px(108.) } else { px(188.) })
        .text_color(cx.theme().muted_foreground)
        .accessibility_label(name)
        .tooltip(name)
}

pub(super) fn environment_label(icon: &'static str, size: f32, label: Option<String>) -> Div {
    tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
        .child(app_icon(icon).size(px(size)).flex_shrink_0())
        .when_some(label, |row, label| {
            row.child(div().min_w_0().truncate().child(label))
        })
}
