use gpui_kit::component::FocusableExt;
mod actions;
pub(super) use actions::delete_session_item;
mod cache;
pub(super) mod menu_keys;
mod motion;
pub(super) use motion::RowMotion;
mod selection;
pub(super) use selection::Selection;
mod preview;
mod pull_requests;
use super::*;
use super::{header::ForkFeedback, panes::PaneDrag};
use cache::{EndMark, RowCache, RowClock};
use gpui_kit::component::menu::PopupMenu;
use menu_keys::{MenuKeys, Shortcut};
pub(super) use pull_requests::State as PullRequestState;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct SidebarPreferences {
    pub(super) width: f32,
    pub(super) collapsed: bool,
    collapsed_projects: HashSet<Uuid>,
    show_all: HashSet<Uuid>,
    pins_collapsed: bool,
}

impl Default for SidebarPreferences {
    fn default() -> Self {
        Self {
            width: logical_width(SIDEBAR_WIDTH),
            collapsed: false,
            collapsed_projects: HashSet::new(),
            show_all: HashSet::new(),
            pins_collapsed: false,
        }
    }
}

pub(super) struct SidebarDrawer {
    compact: bool,
    pub(super) open: bool,
    focus: FocusHandle,
    docked_focus: FocusHandle,
    pub(super) opener: FocusHandle,
    restore: Option<WeakFocusHandle>,
    closing: Option<Task<()>>,
}

impl SidebarDrawer {
    pub(super) fn visible(&self) -> bool {
        self.compact && (self.open || self.closing.is_some())
    }

    pub(super) fn new(window: &Window, cx: &Context<App>) -> Self {
        Self {
            compact: narrow_window(window.viewport_size().width),
            open: false,
            focus: cx.focus_handle(),
            docked_focus: cx.focus_handle(),
            opener: cx.focus_handle(),
            restore: None,
            closing: None,
        }
    }
}

fn narrow_window(width: Pixels) -> bool {
    width <= px(900.)
}
fn drawer_width(width: Pixels) -> Pixels {
    (width - px(56.)).max(px(1.)).min(px(264.))
}

impl App {
    pub(super) fn sidebar_has_corner(&self) -> bool {
        self.sidebar_drawer.compact || self.sidebar_prefs.collapsed
    }

    pub(super) fn sync_sidebar_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let compact = narrow_window(window.viewport_size().width);
        if self.sidebar_drawer.compact == compact {
            return;
        }
        self.sidebar_drawer.compact = compact;
        self.sidebar_drawer.closing = None;
        let sidebar_had_focus = self
            .sidebar_drawer
            .docked_focus
            .contains_focused(window, cx);
        self.close_sidebar_drawer(true, window, cx);
        if compact && sidebar_had_focus {
            self.sidebar_drawer.opener.focus(window, cx);
        } else if !compact
            && self.sidebar_drawer.opener.is_focused(window)
            && !self.sidebar_prefs.collapsed
        {
            self.sidebar_drawer.docked_focus.focus(window, cx);
        }
    }

    pub(super) fn close_sidebar_drawer(
        &mut self,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.sidebar_drawer.open {
            return false;
        }
        self.sidebar_drawer.open = false;
        if self.sidebar_drawer.compact && !cx.reduce_motion() {
            self.sidebar_drawer.closing = Some(cx.spawn_in(window, async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(380))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.sidebar_drawer.closing = None;
                    cx.notify();
                });
            }));
        }
        let previous = self
            .sidebar_drawer
            .restore
            .take()
            .and_then(|weak| weak.upgrade());
        if restore {
            previous
                .unwrap_or_else(|| self.sidebar_drawer.opener.clone())
                .focus(window, cx);
        } else if self.sidebar_drawer.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
        cx.notify();
        true
    }

    pub(super) fn drawer_overlay(
        &mut self,
        is_macos: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use gpui_kit::component::FocusTrapElement;
        let width = drawer_width(window.viewport_size().width);
        let open = self.sidebar_drawer.open;
        let opacity = if cx.theme().is_dark() { 0.55 } else { 0.28 };
        let scrim = palette::tint(cx.theme().overlay, opacity);
        let edge = BoxShadow::new(
            gpui_kit::px(0.),
            px(24.),
            palette::tint(cx.theme().overlay, 0.28),
        )
        .blur_radius(px(24.))
        .spread_radius(px(-12.));
        let panel = div()
            .id("sidebar-drawer")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(width)
            .h_full()
            .flex()
            .rounded_tr(px(18.))
            .rounded_br(px(18.))
            .shadow(vec![edge])
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .overflow_hidden()
            .occlude()
            .child(self.sidebar(is_macos, width, window, cx))
            .focus_trap("sidebar-drawer-focus", &self.sidebar_drawer.focus)
            .with_animation(
                if open {
                    "sidebar-slide-in"
                } else {
                    "sidebar-slide-out"
                },
                Animation::new(Duration::from_millis(if open { 420 } else { 380 }))
                    .with_easing(|t| 1. - (1. - t).powi(3)),
                move |el, t| el.left((width + px(24.)) * if open { t - 1. } else { -t }),
            );
        div()
            .id("sidebar-overlay")
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("sidebar-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(scrim)
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_sidebar_drawer(true, window, cx);
                    }))
                    .with_animation(
                        if open {
                            "sidebar-scrim-in"
                        } else {
                            "sidebar-scrim-out"
                        },
                        Animation::new(Duration::from_millis(300)),
                        move |el, t| el.opacity(if open { t } else { 1. - t }),
                    ),
            )
            .child(panel)
            .when(!open, |el| el.child(div().absolute().inset_0().occlude()))
    }
}

impl App {
    fn save_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self
            .controller
            .repo
            .set_preference_value("sidebar", &self.sidebar_prefs)
        {
            window.push_notification(Notification::error(error.to_string()), cx);
        }
    }

    pub(super) fn set_sidebar_collapsed(
        &mut self,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |host, cx| {
                    host.set_sidebar_collapsed(collapsed, window, cx)
                });
            });
            return;
        }
        if self.sidebar_drawer.compact {
            if collapsed {
                self.close_sidebar_drawer(true, window, cx);
            } else if !self.sidebar_drawer.open {
                self.sidebar_drawer.restore = window.focused(cx).map(|handle| handle.downgrade());
                self.sidebar_drawer.closing = None;
                self.sidebar_drawer.open = true;
                self.sidebar_drawer.focus.focus(window, cx);
                cx.notify();
            }
            return;
        }
        self.sidebar_prefs.collapsed = collapsed;
        self.save_sidebar(window, cx);
        cx.notify();
    }

    pub(super) fn set_sidebar_width(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let width = logical_width(width);
        if (self.sidebar_prefs.width - width).abs() < 0.5 {
            return;
        }
        self.sidebar_prefs.width = width;
        self.sidebar_width_save = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = weak.update_in(cx, |this, window, cx| this.save_sidebar(window, cx));
        }));
        cx.notify();
    }

    fn toggle_project(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar_prefs.collapsed_projects.remove(&id) {
            self.sidebar_prefs.collapsed_projects.insert(id);
        }
        self.save_sidebar(window, cx);
        cx.notify();
    }

    pub(super) fn reveal_selected_sidebar_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_guest() {
            return;
        }
        let Some(session) = self.focused_session(cx).and_then(|id| {
            self.controller
                .snapshot
                .sessions
                .iter()
                .find(|s| s.id == id)
        }) else {
            return;
        };
        let changed = if session.pinned {
            std::mem::take(&mut self.sidebar_prefs.pins_collapsed)
        } else {
            self.sidebar_prefs
                .collapsed_projects
                .remove(&session.project_id)
        };
        if changed {
            self.save_sidebar(window, cx);
        }
    }

    fn toggle_session_limit(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar_prefs.show_all.remove(&id) {
            self.sidebar_prefs.show_all.insert(id);
        }
        self.save_sidebar(window, cx);
        cx.notify();
    }

    fn toggle_pins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_prefs.pins_collapsed = !self.sidebar_prefs.pins_collapsed;
        self.save_sidebar(window, cx);
        cx.notify();
    }
}

impl App {
    pub(super) fn sidebar(
        &mut self,
        header: bool,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snapshot = &self.controller.snapshot;
        let now = std::time::Instant::now();
        self.sidebar_motion.update(now, snapshot);
        let sidebar_sessions: Vec<_> = snapshot
            .sessions
            .iter()
            .filter(|session| !session.archived && is_sent_session(session))
            .chain(self.sidebar_motion.sessions(now))
            .collect();
        let muted = cx.theme().muted_foreground;
        let (inset_left, inset_right) = if self.sidebar_drawer.compact {
            (px(12.), px(10.))
        } else {
            (px(10.), px(8.))
        };
        let scroll = window
            .use_keyed_state("sidebar-tree-scroll", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let mut cache_clock = RowClock::new();
        let mut tree = TreeFocus {
            rows: Vec::new(),
            scroll: scroll.clone(),
        };

        let focused = self.focused_session(cx);
        let new_selected = self.page.is_none()
            && focused.is_none_or(|id| !sidebar_sessions.iter().any(|s| s.id == id));
        let shortcuts = div().flex().flex_col().flex_shrink_0().child(
            sidebar_nav(
                "new-chat",
                "新建会话",
                "icons/hugeicons/message-square-plus.svg",
                new_selected,
                None,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
        );
        let mut pinned: Vec<_> = sidebar_sessions
            .iter()
            .copied()
            .filter(|session| {
                session.pinned
                    && !session.archived
                    && snapshot
                        .projects
                        .iter()
                        .any(|p| p.id == session.project_id && !p.archived)
            })
            .collect();
        pinned.sort_by_key(|a| std::cmp::Reverse(a.updated_ms));

        let mut list = vec![shortcuts.into_any_element()];

        if !pinned.is_empty() {
            let closed = self.sidebar_prefs.pins_collapsed;
            let focus = tree.add(TreeItem::Pins, list.len(), window, cx);
            list.push(
                div()
                    .mt(px(16.))
                    .mb(px(4.))
                    .flex_shrink_0()
                    .flex()
                    .child(
                        Button::new("pinned-section")
                            .focus_ring(false)
                            .track_focus(&focus)
                            .ghost()
                            .small()
                            .h(px(16.))
                            .px(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(muted)
                                    .child("置顶")
                                    .child(
                                        app_icon(if closed {
                                            "icons/hugeicons/arrow-right.svg"
                                        } else {
                                            "icons/hugeicons/arrow-down.svg"
                                        })
                                        .size(px(12.)),
                                    ),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_pins(window, cx)),
                            ),
                    )
                    .into_any_element(),
            );
            if !closed {
                for session in &pinned {
                    if let Some(leaving) = self.sidebar_motion.leaving(session.id, now, cx) {
                        list.push(leaving.into_any_element());
                        continue;
                    }
                    let focus = tree.add(TreeItem::Session(session.id), list.len(), window, cx);
                    let row = self.session_row(session, &focus, &mut cache_clock, window, cx);
                    list.push(self.sidebar_motion.reveal(session.id, now, row));
                }
            }
        }

        list.push(
            sidebar_heading("项目", cx)
                .group("projects-section")
                .child(
                    Button::new("add-project")
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .icon(app_icon("icons/hugeicons/add.svg").size(crate::ui::tokens::ICON_SM))
                        .tooltip("添加项目文件夹")
                        .opacity(0.65)
                        .group_hover("projects-section", |style| style.opacity(1.))
                        .on_click(cx.listener(|this, _, window, cx| this.add_project(window, cx))),
                )
                .into_any_element(),
        );

        let mut projects: Vec<_> = snapshot
            .projects
            .iter()
            .filter(|p| {
                !p.archived && (!p.scratch || sidebar_sessions.iter().any(|s| s.project_id == p.id))
            })
            .collect();
        projects.sort_by_key(|p| p.scratch);
        if projects.is_empty() {
            list.push(sidebar_empty("暂无项目", false, cx).into_any_element());
        }
        for project in projects {
            let mut sessions: Vec<_> = sidebar_sessions
                .iter()
                .copied()
                .filter(|session| {
                    session.project_id == project.id && !session.pinned && !session.archived
                })
                .collect();
            sessions.sort_by_key(|a| std::cmp::Reverse(a.updated_ms));
            let id = project.id;
            let expanded = !self.sidebar_prefs.collapsed_projects.contains(&id);
            let focus = tree.add(TreeItem::Project(id), list.len(), window, cx);
            list.push(
                self.project_row(project, expanded, &focus, window, cx)
                    .into_any_element(),
            );
            if expanded {
                if sessions.is_empty() {
                    list.push(sidebar_empty("暂无对话", true, cx).into_any_element());
                }
                let all_rows = self.sidebar_prefs.show_all.contains(&id);
                let mut hidden = 0;
                for (index, session) in sessions.iter().enumerate() {
                    if let Some(leaving) = self.sidebar_motion.leaving(session.id, now, cx) {
                        list.push(leaving.into_any_element());
                        continue;
                    }
                    let status = self.session_row_status(session);
                    if show_session(
                        index,
                        all_rows,
                        status,
                        self.session_in_panes(session.id, cx),
                    ) {
                        let focus = tree.add(TreeItem::Session(session.id), list.len(), window, cx);
                        let row = self.session_row(session, &focus, &mut cache_clock, window, cx);
                        list.push(self.sidebar_motion.reveal(session.id, now, row));
                    } else {
                        hidden += 1;
                    }
                }
                if sessions.len() > 5 && (all_rows || hidden > 0) {
                    let focus = tree.add(TreeItem::More(id), list.len(), window, cx);
                    list.push(
                        Button::new(SharedString::from(format!("project-more-{id}")))
                            .focus_ring(false)
                            .flex_shrink_0()
                            .track_focus(&focus)
                            .ghost()
                            .w_full()
                            .h(tokens::CONTROL_MD)
                            .pl(px(30.))
                            .child(
                                div()
                                    .w_full()
                                    .text_left()
                                    .text_size(tokens::TEXT_BODY)
                                    .text_color(muted)
                                    .child(if all_rows {
                                        "收起".into()
                                    } else {
                                        format!("再显示 {hidden} 项")
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_session_limit(id, window, cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
        }

        self.sidebar_motion.remember_layout(
            scroll.clone(),
            tree.rows
                .iter()
                .filter_map(|(item, _, index)| match item {
                    TreeItem::Session(id) => Some((*id, *index)),
                    _ => None,
                })
                .collect(),
        );
        self.sidebar_selection.order = tree
            .rows
            .iter()
            .filter_map(|(item, _, _)| match item {
                TreeItem::Session(id) => Some(*id),
                _ => None,
            })
            .collect();
        let visible_pr_rows = tree
            .rows
            .iter()
            .filter_map(|(item, _, _)| match item {
                TreeItem::Session(id) => Some(*id),
                _ => None,
            })
            .collect::<HashSet<_>>();
        cache_clock.arm(window, cx);

        // Sidebar footer: local device badge on left; theme toggle, archived drawer, settings on right.
        let archived_count = snapshot.projects.iter().filter(|p| p.archived).count()
            + snapshot.sessions.iter().filter(|s| s.archived).count();
        self.sync_sidebar_pull_requests(visible_pr_rows, cx);
        let (theme_icon, theme_tip) = self.theme_preference.icon_and_tooltip();
        let footer = div()
            .px_2p5()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .size(px(21.))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                app_icon("icons/hugeicons/laptop.svg")
                                    .size(crate::ui::tokens::ICON_SM)
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        div().min_w_0().flex().flex_col().child(
                            div()
                                .truncate()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().sidebar_foreground)
                                .child(if cfg!(target_os = "macos") {
                                    "这台 Mac"
                                } else {
                                    "本地工作区"
                                }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .flex_shrink_0()
                    .child(
                        icon_button(
                            "cycle-theme",
                            theme_icon,
                            px(15.),
                            px(26.),
                            theme_tip,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_theme_preference(this.theme_preference.next(), window, cx);
                        })),
                    )
                    .when(archived_count > 0, |row| {
                        row.child(
                            icon_button(
                                "open-archived",
                                "icons/hugeicons/archive.svg",
                                px(15.),
                                px(26.),
                                "查看已归档项目与会话",
                                false,
                                cx,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_archived_settings(window, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        Button::new("open-settings")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .compact()
                            .size(px(26.))
                            .p_0()
                            .icon(
                                app_icon("icons/hugeicons/settings.svg")
                                    .size(crate::ui::tokens::ICON_MD),
                            )
                            .accessibility_label("设置")
                            .tooltip("设置")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window, cx);
                            })),
                    ),
            );

        div()
            .relative()
            .w(width)
            .h_full()
            .when(!self.sidebar_drawer.compact, |el| {
                el.track_focus(&self.sidebar_drawer.docked_focus)
            })
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .when(header, |v| v.child(self.traffic_light_row(cx)))
            .child(div().relative().child(Self::brand_row(cx)).when(
                self.sidebar_drawer.compact && !header,
                |el| {
                    el.child(
                        div().absolute().right_2().top_0().child(
                            Button::new("drawer-close")
                                .focus_ring(false)
                                .ghost()
                                .small()
                                .icon(app_icon("icons/hugeicons/close.svg").size(px(16.)))
                                .accessibility_label("关闭侧栏")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_sidebar_collapsed(true, window, cx)
                                })),
                        ),
                    )
                },
            ))
            .child(
                div()
                    .tab_group()
                    .flex()
                    .flex_col()
                    .children(list)
                    .id("sidebar-tree")
                    .flex_1()
                    .min_h_0()
                    .pl(inset_left)
                    .pr(inset_right)
                    .mt(px(4.))
                    .pb_2()
                    .track_scroll(&scroll)
                    .overflow_y_scroll()
                    .vertical_scrollbar(&scroll)
                    .on_key_down(cx.listener(move |this, event, window, cx| {
                        tree.key_down(this, event, window, cx)
                    })),
            )
            .child(footer)
            .children(self.sidebar_motion.overlay(now, window))
            .when(!self.sidebar_drawer.compact, |el| {
                el.child(
                    resize_handle("sidebar-resize", Axis::Horizontal)
                        .inside(HandleEdge::Trailing)
                        .on_drag(SidebarResize, |drag, _, _, cx| cx.new(|_| *drag))
                        .on_double_click(cx.listener(|this, _, window, cx| {
                            this.set_sidebar_width(SIDEBAR_WIDTH, window, cx)
                        })),
                )
            })
    }

    fn session_row(
        &self,
        session: &fastvibe_core::Session,
        focus: &FocusHandle,
        clock: &mut RowClock,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = session.id;
        let group = SharedString::from(format!("session-row-{id}"));
        let in_view = self.session_in_panes(id, cx);
        let active = self.page.is_none() && self.focused_session(cx) == Some(id);
        let renaming = !self.renaming_header && self.renaming == Some((id, false));
        let pinned = session.pinned;
        let unread = session.unread;
        let shown = self.controller.is_session_shown(id);
        let can_archive = self.controller.session_closing(id).is_none()
            && !session.checkout_pending()
            && !self.controller.preparing_checkout(id);
        let idle =
            !session.state.is_active() && can_archive && !self.controller.has_running_side_chat(id);
        let is_failed = session.state == fastvibe_core::harness::RunState::Failed;
        let weak = cx.weak_entity();
        let title = session.title.clone();
        let requests = self.sidebar_prs(session, cx);
        let worktree = self.worktree_label(session, cx);
        let managed_worktree = session.checkout.as_ref().map(|tree| tree.path.clone());
        let folder = session.working_directory.clone();
        let context = {
            let weak = weak.clone();
            let title = title.clone();
            let requests = requests.clone();
            move |mut menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                let Some(owner) = weak.upgrade() else {
                    return menu;
                };
                let app = owner.read(cx);
                if let Some(ids) = app.sidebar_selection.group(id) {
                    return actions::group_menu(menu, &owner, ids.to_vec(), cx);
                }
                let running = app.controller.running().iter().find_map(|(&run, state)| {
                    (state.session_id == id).then_some((run, state.stopping))
                });
                let last_run = if idle && is_failed {
                    app.controller.repo.latest_run_id(id).ok().flatten()
                } else {
                    None
                };
                let settled = app
                    .controller
                    .repo
                    .latest_forkable_run_id(id)
                    .ok()
                    .flatten();
                let can_fork = can_archive && !app.controller.forking(id);
                let mut keys = MenuKeys::default();
                if let Some((run, stopping)) = running {
                    let stop = weak.clone();
                    menu = menu
                        .item(keys.item(
                            "停止生成",
                            app_icon("icons/hugeicons/square.svg"),
                            Shortcut::Stop,
                            !stopping,
                            move |_, window, cx| {
                                let _ = stop.update(cx, |app, cx| {
                                    if let Err(error) = app.controller.stop(run) {
                                        app.report(error, window, cx);
                                    }
                                    cx.notify();
                                });
                            },
                        ))
                        .separator();
                } else if is_failed && let Some(run) = last_run {
                    let retry = weak.clone();
                    menu = menu
                        .item(keys.item(
                            "重试",
                            app_icon("icons/hugeicons/refresh.svg"),
                            Shortcut::Letter("t"),
                            true,
                            move |_, window, cx| {
                                let _ = retry.update(cx, |app, cx| {
                                    app.retry_session_turn(id, run, window, cx)
                                });
                            },
                        ))
                        .separator();
                }
                let pin = weak.clone();
                let read = weak.clone();
                let rename = weak.clone();
                let archive = weak.clone();
                let title = title.clone();
                menu = menu
                    .item(keys.item(
                        if pinned { "取消置顶" } else { "置顶" },
                        app_icon(if pinned {
                            "icons/hugeicons/pin-off.svg"
                        } else {
                            "icons/hugeicons/pin.svg"
                        }),
                        Shortcut::Letter("p"),
                        true,
                        move |_, window, cx| {
                            let _ =
                                pin.update(cx, |this, cx| this.toggle_pin(id, !pinned, window, cx));
                        },
                    ))
                    .item(keys.item(
                        if unread {
                            "标为已读"
                        } else {
                            "标为未读"
                        },
                        app_icon("icons/hugeicons/view.svg"),
                        Shortcut::Letter("u"),
                        unread || !shown,
                        move |_, window, cx| {
                            let _ = read.update(cx, |app, cx| {
                                match app.controller.mark_session_unread(id, !unread) {
                                    Ok(()) => app.catalog_changed(window, cx),
                                    Err(e) => app.report(e, window, cx),
                                }
                                cx.notify();
                            });
                        },
                    ))
                    .item(keys.item(
                        "重命名",
                        app_icon("icons/hugeicons/pencil-edit.svg"),
                        Shortcut::Letter("r"),
                        true,
                        move |_, window, cx| {
                            let _ = rename.update(cx, |this, cx| {
                                this.begin_rename(id, false, title.clone(), window, cx)
                            });
                        },
                    ));
                if let Some(run) = settled {
                    let fork = weak.clone();
                    menu = keys.fork_items(
                        menu.separator(),
                        "分叉会话",
                        managed_worktree.is_some(),
                        can_fork,
                        move |location, window, cx| {
                            let _ = fork.update(cx, |app, cx| {
                                if let Some(peer) = app.focused_peer() {
                                    app.enter_panes(window, cx);
                                    peer.update(cx, |pane, cx| {
                                        pane.fork_chat_through(
                                            id,
                                            run,
                                            location,
                                            ForkFeedback::Notification,
                                            window,
                                            cx,
                                        )
                                    });
                                } else {
                                    app.fork_chat_through(
                                        id,
                                        run,
                                        location,
                                        ForkFeedback::Notification,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        },
                    );
                }
                menu = menu
                    .separator()
                    .when(!in_view, |menu| {
                        menu.submenu_with_icon(
                            Some(app_icon("icons/hugeicons/split-right.svg")),
                            "在分屏中打开",
                            window,
                            cx,
                            {
                                let target = weak.clone();
                                move |menu, _, cx| {
                                    super::header::split_items(menu, &target, Some(id), cx)
                                }
                            },
                        )
                    })
                    .when(!requests.is_empty(), |menu| {
                        let requests = requests.clone();
                        menu.submenu_with_icon(
                            Some(app_icon("icons/hugeicons/pull-request.svg")),
                            "拉取请求",
                            window,
                            cx,
                            move |menu, _, _| pull_requests::menu(menu, &requests),
                        )
                    })
                    .item(keys.reveal_folder(folder.clone()))
                    .separator()
                    .when(
                        managed_worktree.as_ref().is_some_and(|path| path.is_dir()),
                        |menu| {
                            let target = weak.clone();
                            menu.item(
                                PopupMenuItem::new("移除工作树…")
                                    .icon(app_icon("icons/hugeicons/delete.svg"))
                                    .disabled(!idle)
                                    .on_click(move |_, window, cx| {
                                        let _ = target.update(cx, |app, cx| {
                                            app.review_worktree_removals(
                                                vec![id],
                                                RemovalReason::Manual,
                                                window,
                                                cx,
                                            )
                                        });
                                    }),
                            )
                        },
                    )
                    .item(keys.item(
                        "归档",
                        app_icon("icons/hugeicons/archive.svg"),
                        Shortcut::Letter("a"),
                        can_archive,
                        move |_, window, cx| {
                            let _ = archive
                                .update(cx, |this, cx| this.archive_sessions(vec![id], window, cx));
                        },
                    ))
                    .item(delete_session_item(&mut keys, weak.clone(), id, idle));
                keys.install(&menu, cx);
                menu
            }
        };
        let focused = window.last_input_was_keyboard() && focus.contains_focused(window, cx);
        let status = self.session_row_status(session);
        let starting = session.state == fastvibe_core::harness::RunState::Starting;
        let cache = RowCache::for_session(session, status);
        let now = clock.observe(cache);
        let gone = cache.gone_label(now);
        let idle = cache.end_mark(now, unread);
        let hint = match (&idle, status) {
            (EndMark::Expiring(label), SessionStatus::Idle) => Some(label.as_str()),
            _ => gone,
        };
        let mut label = hint.map_or_else(|| title.clone(), |hint| format!("{title}，{hint}"));
        if let Some(worktree) = &worktree {
            label.push_str(&format!("，{}", worktree.title()));
        }
        let payload = PaneDrag::Session(id, title.clone());
        let picked = self.sidebar_selection.ids.contains(&id);
        let selected = active || picked || (in_view && self.page.is_none());
        let icon_grayscale = gone.is_some() || !selected;
        let picked_bg = palette::tint(cx.theme().info, 0.12);
        let mut row = sidebar_item(group.clone(), focus, picked.then_some(picked_bg), cx)
            .aria_label(label)
            .aria_selected(active || picked)
            .when(!active && in_view && self.page.is_none(), |el| {
                el.aria_description("在其他窗格中打开")
                    .bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .when(active, |el| {
                el.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .when(picked, |el| el.bg(picked_bg))
            .when(!renaming, |el| {
                el.on_drag(payload, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let front = this
                            .page
                            .is_none()
                            .then(|| this.focused_session(cx))
                            .flatten();
                        if this.sidebar_selection.pick(id, front, event.modifiers()) {
                            cx.stop_propagation();
                            cx.notify();
                        } else if event.click_count() == 2 {
                            this.begin_rename(id, false, title.clone(), window, cx);
                        } else {
                            this.select_session(id, window, cx);
                        }
                    }))
            })
            .context_menu(context.clone())
            .child(
                div()
                    .size(SIDEBAR_ICON_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .when(gone.is_some(), |mark| mark.opacity(0.4))
                    .child(palette::session_mark(
                        session.harness,
                        px(14.),
                        icon_grayscale,
                        cx,
                    )),
            );
        if renaming {
            return row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.rename_input).focus_ring(false).small()),
                )
                .into_any_element();
        }
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(session.title.clone()),
        );
        let status_mark = sidebar_status(status, starting, idle, group.clone(), focused, cx);
        let tools = row_tools(group, focused, cx)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row_tool(
                    format!("session-menu-{id}"),
                    "icons/hugeicons/more-horizontal.svg",
                    15.,
                    "更多操作",
                )
                .dropdown_menu(context),
            )
            .child(
                row_tool(
                    format!("session-pin-{id}"),
                    if pinned {
                        "icons/hugeicons/pin-off.svg"
                    } else {
                        "icons/hugeicons/pin.svg"
                    },
                    14.,
                    if pinned { "取消置顶" } else { "置顶" },
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| this.toggle_pin(id, !pinned, window, cx));
                }),
            );
        preview::PreviewRow {
            row,
            worktree,
            requests,
            tail: [status_mark.into_any_element(), tools.into_any_element()],
            focus: focus.clone(),
            session: id,
            owner: cx.weak_entity(),
        }
        .into_any_element()
    }

    fn project_row(
        &self,
        project: &fastvibe_core::Project,
        expanded: bool,
        focus: &FocusHandle,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = project.id;
        let group = SharedString::from(format!("project-row-{id}"));
        let weak = cx.weak_entity();
        let name = project.name.clone();
        let allows_settings = !project.scratch;
        let context = {
            let name = name.clone();
            let path = project.path.clone();
            let weak = weak.clone();
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                let settings = weak.clone();
                let archives = weak.clone();
                let rename = weak.clone();
                let remove = weak.clone();
                let rename_name = name.clone();
                let remove_name = name.clone();
                let path = path.clone();
                menu.item(
                    PopupMenuItem::new(if cfg!(target_os = "macos") {
                        "在访达中显示"
                    } else {
                        "在文件管理器中显示"
                    })
                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                )
                .item(PopupMenuItem::new("重命名").on_click(move |_, window, cx| {
                    let _ = rename.update(cx, |this, cx| {
                        this.begin_rename(id, true, rename_name.clone(), window, cx)
                    });
                }))
                .when(allows_settings, |menu| {
                    menu.item(
                        PopupMenuItem::new("Worktree 设置…").on_click(move |_, w, cx| {
                            let _ = settings
                                .update(cx, |app, cx| app.open_worktree_settings(id, w, cx));
                        }),
                    )
                })
                .separator()
                .item(
                    PopupMenuItem::new("查看已归档会话")
                        .icon(app_icon("icons/hugeicons/archive.svg"))
                        .on_click(move |_, w, cx| {
                            let _ =
                                archives.update(cx, |app, cx| app.open_archived_settings(w, cx));
                        }),
                )
                .separator()
                .item(PopupMenuItem::new("移除").on_click(move |_, window, cx| {
                    let _ = remove.update(cx, |this, cx| {
                        this.confirm_remove_project(id, remove_name.clone(), window, cx)
                    });
                }))
            }
        };
        let focused = window.last_input_was_keyboard() && focus.contains_focused(window, cx);
        let renaming = self.renaming == Some((id, true));
        let mut row = sidebar_item(group.clone(), focus, None, cx)
            .aria_label(name.clone())
            .aria_expanded(expanded)
            .when(!renaming, |el| {
                el.on_click(
                    cx.listener(move |this, _, window, cx| this.toggle_project(id, window, cx)),
                )
            })
            .child(
                app_icon(if expanded {
                    "icons/hugeicons/folder-open.svg"
                } else {
                    "icons/hugeicons/folder.svg"
                })
                .size(SIDEBAR_ICON_SIZE)
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground),
            );
        if renaming {
            return row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.rename_input).focus_ring(false).small()),
                )
                .into_any_element();
        }
        row = row.child(div().min_w_0().truncate().child(name)).child(
            div()
                .ml(px(-4.))
                .flex_1()
                .min_w_0()
                .text_color(cx.theme().muted_foreground)
                .when(!focused, |el| {
                    el.invisible().group_hover(group.clone(), |el| el.visible())
                })
                .child(
                    app_icon(if expanded {
                        "icons/hugeicons/arrow-down.svg"
                    } else {
                        "icons/hugeicons/arrow-right.svg"
                    })
                    .size(px(12.)),
                ),
        );
        if !expanded {
            let status = self.project_aggregated_status(id);
            if status != SessionStatus::Idle {
                row = row.child(sidebar_status(
                    status,
                    false,
                    EndMark::Empty,
                    group.clone(),
                    focused,
                    cx,
                ));
            }
        }
        let row = row.child(
            row_tools(group, focused, cx)
                .when(!project.scratch, |tools| {
                    tools.child(
                        row_tool(
                            format!("project-menu-{id}"),
                            "icons/hugeicons/more-horizontal.svg",
                            15.,
                            "更多操作",
                        )
                        .dropdown_menu(context.clone()),
                    )
                })
                .child(
                    row_tool(
                        format!("project-new-{id}"),
                        "icons/hugeicons/pencil-edit.svg",
                        14.,
                        "在项目中新建会话",
                    )
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = weak.update(cx, |this, cx| this.new_project_chat(id, window, cx));
                    }),
                ),
        );
        if project.scratch {
            row.into_any_element()
        } else {
            row.context_menu(context).into_any_element()
        }
    }
}

fn sidebar_item(
    group: SharedString,
    focus: &FocusHandle,
    picked: Option<Hsla>,
    cx: &Context<App>,
) -> Stateful<Div> {
    let accent = cx.theme().sidebar_accent;
    div()
        .id(group.clone())
        .group(group)
        .key_context(WORKSPACE_CONTROLS)
        .role(accesskit::Role::Button)
        .track_focus(focus)
        .tab_index(0)
        .focus_visible(|el| el.bg(picked.unwrap_or(accent)))
        .hover(|el| {
            el.bg(picked.unwrap_or_else(|| sidebar_hover(accent)))
                .pr(px(56.))
        })
        .relative()
        .flex()
        .w_full()
        .flex_shrink_0()
        .h(SIDEBAR_ROW_HEIGHT)
        .items_center()
        .gap(SIDEBAR_ROW_GAP)
        .px(px(6.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(cx.theme().sidebar_foreground)
}

fn row_tools(group: SharedString, focused: bool, cx: &Context<App>) -> Div {
    div()
        .absolute()
        .right(px(4.))
        .top(px(3.))
        .h(px(24.))
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded(px(6.))
        .bg(cx.theme().sidebar_accent)
        .when(!focused, |el| {
            el.invisible().group_hover(group, |el| el.visible())
        })
}

fn row_tool(id: String, icon: &'static str, glyph: f32, label: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .focus_ring(false)
        .ghost()
        .xsmall()
        .size(px(24.))
        .p_0()
        .rounded(px(6.))
        .icon(app_icon(icon).size(px(glyph)))
        .accessibility_label(label)
        .tooltip(label)
}

fn status_mark(status: SessionStatus, starting: bool, cx: &gpui_kit::App) -> Stateful<Div> {
    let color = palette::status_color(status, cx);
    let mark = div()
        .id("row-status")
        .size(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    match status {
        SessionStatus::WaitingForYou => mark.aria_label("等待处理").child(
            div()
                .size(px(14.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette::tint(color, 0.15))
                .child(palette::status_dot(status, cx)),
        ),
        SessionStatus::Running if starting => mark
            .aria_label("正在启动")
            .child(transcript::thinking_dots(cx)),
        SessionStatus::Running => mark
            .aria_label("运行中")
            .child(transcript::working_dots(cx)),
        SessionStatus::Failed => mark.aria_label("失败").child(
            app_icon("icons/hugeicons/alert.svg")
                .size(px(14.))
                .text_color(color),
        ),
        SessionStatus::Idle => mark,
    }
}

fn sidebar_status(
    status: SessionStatus,
    starting: bool,
    idle: EndMark,
    group: SharedString,
    focused: bool,
    cx: &Context<App>,
) -> Stateful<Div> {
    status_mark(status, starting, cx)
        .when(status == SessionStatus::Idle, |mark| match idle {
            EndMark::Empty => mark,
            EndMark::Expiring(label) => mark.aria_label(label).child(cache::ring(cx)),
            EndMark::Unread => mark
                .aria_label("未读")
                .child(div().size(px(6.)).rounded_full().bg(cx.theme().info)),
        })
        .when(focused, |el| el.invisible())
        .group_hover(group, |el| el.invisible())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TreeItem {
    Pins,
    Project(Uuid),
    Session(Uuid),
    More(Uuid),
}

struct TreeFocus {
    rows: Vec<(TreeItem, FocusHandle, usize)>,
    scroll: ScrollHandle,
}

impl TreeFocus {
    fn add(
        &mut self,
        row: TreeItem,
        child_index: usize,
        window: &mut Window,
        cx: &mut Context<App>,
    ) -> FocusHandle {
        let key = SharedString::from(format!("sidebar-focus-{row:?}"));
        let handle = window
            .use_keyed_state(key, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        self.rows.push((row, handle.clone(), child_index));
        handle
    }

    fn key_down(
        &self,
        app: &mut App,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<App>,
    ) {
        if event.keystroke.modifiers.modified() || app.renaming.is_some() {
            return;
        }
        let Some(index) = self
            .rows
            .iter()
            .position(|(_, focus, _)| focus.is_focused(window))
        else {
            return;
        };
        let row = self.rows[index].0;
        let key = event.keystroke.key.as_str();
        let mut target = None;
        match (key, row) {
            ("escape", _) if app.sidebar_selection.clear() => cx.notify(),
            ("up", _) => target = Some(index.saturating_sub(1)),
            ("down", _) => target = Some((index + 1).min(self.rows.len() - 1)),
            ("home", _) => target = Some(0),
            ("end", _) => target = Some(self.rows.len() - 1),
            ("left" | "right", TreeItem::Project(_) | TreeItem::Pins) => {
                let collapsed = match row {
                    TreeItem::Project(id) => app.sidebar_prefs.collapsed_projects.contains(&id),
                    _ => app.sidebar_prefs.pins_collapsed,
                };
                if collapsed == (key == "right") {
                    if let TreeItem::Project(id) = row {
                        app.toggle_project(id, window, cx);
                    } else {
                        app.toggle_pins(window, cx);
                    }
                } else if key == "right"
                    && self
                        .rows
                        .get(index + 1)
                        .is_some_and(|(kind, _, _)| matches!(kind, TreeItem::Session(_)))
                {
                    target = Some(index + 1);
                }
            }
            ("left", TreeItem::Session(_) | TreeItem::More(_)) => {
                target = self.rows[..index].iter().rposition(|(kind, _, _)| {
                    matches!(kind, TreeItem::Pins | TreeItem::Project(_))
                });
            }
            ("f2", TreeItem::Project(id)) => {
                if let Some(project) = app
                    .controller
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| p.id == id && !p.scratch)
                {
                    app.begin_rename(id, true, project.name.clone(), window, cx);
                }
            }
            ("f2", TreeItem::Session(id)) => {
                if let Some(session) = app.controller.snapshot.sessions.iter().find(|s| s.id == id)
                {
                    app.begin_rename(id, false, session.title.clone(), window, cx);
                }
            }
            _ => return,
        }
        if let Some(target) = target {
            let (_, handle, child_index) = &self.rows[target];
            handle.focus(window, cx);
            self.scroll.scroll_to_item(*child_index);
            cx.notify();
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

fn sidebar_nav(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    selected: bool,
    count: Option<usize>,
    cx: &Context<App>,
) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .w_full()
        .h(px(30.))
        .px(px(6.))
        .rounded(px(8.))
        .accessibility_label(label)
        .when(selected, |b| b.bg(cx.theme().sidebar_accent))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .text_color(cx.theme().sidebar_foreground)
                .child(app_icon(icon).size(px(16.)))
                .child(div().flex_1().text_left().child(label))
                .when_some(count, |r, n| {
                    r.child(
                        div()
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(n.to_string()),
                    )
                }),
        )
}

fn show_session(index: usize, all: bool, status: SessionStatus, selected: bool) -> bool {
    all || index < 5
        || selected
        || matches!(
            status,
            SessionStatus::Running | SessionStatus::WaitingForYou
        )
}

fn is_sent_session(session: &fastvibe_core::Session) -> bool {
    session.updated_ms != 0 || session.state.is_active() || session.checkout_pending()
}

fn sidebar_heading(label: &'static str, cx: &Context<App>) -> Div {
    div()
        .mt(px(16.))
        .flex_shrink_0()
        .mb(px(4.))
        .h(px(16.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

fn sidebar_empty(label: &'static str, nested: bool, cx: &Context<App>) -> impl IntoElement {
    div()
        .h(SIDEBAR_ROW_HEIGHT)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(SIDEBAR_ROW_GAP)
        .pl(if nested { px(30.) } else { px(6.) })
        .pr_2()
        .text_size(crate::ui::tokens::TEXT_CAPTION)
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{SidebarPreferences, drawer_width, narrow_window, px, show_session};
    use crate::ui::SessionStatus;

    #[test]
    fn narrow_drawer_leaves_space_to_dismiss_without_resizing_the_main_pane() {
        assert!(narrow_window(px(900.)));
        assert!(!narrow_window(px(901.)));
        assert_eq!(drawer_width(px(700.)), px(264.));
        assert!((f32::from(drawer_width(px(240.))) - f32::from(px(184.))).abs() < 0.01);
    }

    #[test]
    fn project_preview_keeps_selected_working_and_waiting_sessions() {
        assert!(show_session(4, false, SessionStatus::Idle, false));
        assert!(!show_session(5, false, SessionStatus::Idle, false));
        assert!(show_session(5, false, SessionStatus::Idle, true));
        assert!(show_session(8, false, SessionStatus::WaitingForYou, false));
        assert!(show_session(7, false, SessionStatus::Running, false));
        assert!(show_session(20, true, SessionStatus::Idle, false));
    }

    #[test]
    fn saved_preferences_keep_missing_fields_at_default() {
        let pref: SidebarPreferences = serde_json::from_str(r#"{"collapsed":true}"#).unwrap();
        assert!(pref.collapsed);
        assert!(!pref.pins_collapsed);
        assert!(pref.collapsed_projects.is_empty());
        assert_eq!(pref.width, 272.);
    }

    #[test]
    fn unsent_draft_session_is_hidden_from_sidebar() {
        use fastvibe_core::harness::RunState;
        use fastvibe_core::{HarnessId, SessionStore};
        use std::path::PathBuf;
        use uuid::Uuid;

        let mut store = SessionStore::default();
        let mut session = store
            .create(Uuid::new_v4(), HarnessId::Codex, PathBuf::from("/tmp"))
            .clone();
        assert!(!super::is_sent_session(&session));

        session.draft = "unsent prompt".into();
        assert!(!super::is_sent_session(&session));

        let initial_state = session.state;
        session.state = RunState::Running;
        assert!(super::is_sent_session(&session));

        session.state = initial_state;
        session.updated_ms = 1_700_000_000_000;
        assert!(super::is_sent_session(&session));
    }
}
