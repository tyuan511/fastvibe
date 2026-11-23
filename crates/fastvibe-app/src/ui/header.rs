//! Desktop conversation title bar and session actions.
use gpui_kit::component::FocusableExt;
pub(super) mod plan;
pub(super) mod pull_request;
use super::panes::PaneDrag;
use super::sidebar::menu_keys::{MenuKeys, Shortcut};
use super::*;
use fastvibe_app::pane_layout::SplitSide;
use fastvibe_core::Session;
use gpui_kit::component::menu::PopupMenu;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ForkFeedback {
    Notification,
    Reply,
}

fn tool_button(id: &'static str, icon: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .small()
        .compact()
        .size(px(28.))
        .p_0()
        .rounded(px(8.))
        .child(app_icon(icon).size(px(16.)))
        .accessibility_label(label)
        .tooltip(label)
}

fn pane_drag_handle<T: InteractiveElement>(mut element: T, payload: PaneDrag) -> T {
    // The kit Button owns its Stateful<Div>, so bind directly to that same
    // click target. GPUI clears its pending click once the drag threshold is met.
    element
        .interactivity()
        .on_drag(payload, |drag, _, _, cx| cx.new(|_| drag.clone()));
    element
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
}

impl App {
    pub(super) fn fork_chat_through(
        &mut self,
        id: Uuid,
        run: Uuid,
        location: ForkLocation,
        feedback: ForkFeedback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if feedback == ForkFeedback::Reply {
            self.reply_fork_errors.remove(&run);
        }
        let job = match self.controller.prepare_fork_job(id, run, location) {
            Ok(job) => job,
            Err(error) => return self.report_fork_error(error, (id, run), feedback, window, cx),
        };
        let pane = cx.weak_entity();
        let host = self.panes.host().unwrap_or_else(|| pane.clone());
        let task = cx.background_spawn(async move { job() });
        window
            .spawn(cx, async move |cx| {
                let result = task.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(fork) => {
                        if let Some(pane) = pane.upgrade() {
                            pane.update(cx, |app, cx| {
                                app.select_session(fork, window, cx);
                            });
                        } else {
                            let _ = host.update(cx, |app, cx| app.select_session(fork, window, cx));
                        }
                    }
                    Err(error) => {
                        if let Some(pane) = pane.upgrade() {
                            pane.update(cx, |app, cx| {
                                app.report_fork_error(error, (id, run), feedback, window, cx);
                            });
                        } else {
                            let _ = host
                                .update(cx, |app, cx| app.report(format!("{error:#}"), window, cx));
                        }
                    }
                });
            })
            .detach();
        cx.notify();
    }

    fn report_fork_error(
        &mut self,
        error: anyhow::Error,
        (id, run): (Uuid, Uuid),
        feedback: ForkFeedback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("{error:#}");
        if feedback == ForkFeedback::Reply && self.controller.snapshot.active_session == Some(id) {
            self.reply_fork_errors.insert(run, text.into());
            cx.notify();
        } else {
            self.report(text, window, cx);
        }
    }

    pub(super) fn collapsed_corner(&self, cx: &Context<Self>) -> Div {
        let (back, forward) = self.history_buttons();
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .flex_shrink_0()
            .key_context(WORKSPACE_CONTROLS)
            .child(
                tool_button(
                    "expand-sidebar",
                    "icons/hugeicons/panel-left-open.svg",
                    "展开侧边栏 · ⌘B",
                )
                .mr(px(6.))
                .track_focus(&self.sidebar_drawer.opener)
                .on_click(
                    cx.listener(|this, _, window, cx| {
                        this.set_sidebar_collapsed(false, window, cx)
                    }),
                ),
            )
            .child(
                tool_button("header-back", "icons/hugeicons/arrow-left.svg", "后退")
                    .disabled(!back)
                    .on_click(cx.listener(|this, _, window, cx| this.navigate(false, window, cx))),
            )
            .child(
                tool_button("header-forward", "icons/hugeicons/arrow-right.svg", "前进")
                    .disabled(!forward)
                    .on_click(cx.listener(|this, _, window, cx| this.navigate(true, window, cx))),
            )
    }

    pub(super) fn chat_header(&self, width: Pixels, welcome: bool, cx: &Context<Self>) -> TitleBar {
        let collapsed = self.pane_has_corner();
        let inset = if cfg!(target_os = "macos") && collapsed {
            corner_tools_x()
        } else {
            px(20.)
        };
        let usable = width - inset - if collapsed { px(104.) } else { px(0.) } - px(12.);
        let mut content = div()
            .key_context(WORKSPACE_CONTROLS)
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap(px(10.));
        if collapsed {
            content = content.child(self.collapsed_corner(cx));
        }
        let mut right = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(2.))
            .key_context(WORKSPACE_CONTROLS)
            .child(
                tool_button(
                    "header-search",
                    "icons/hugeicons/search.svg",
                    if cfg!(target_os = "macos") {
                        "搜索工作区 · ⌘K"
                    } else {
                        "搜索工作区 · Ctrl+K"
                    },
                )
                .on_click(cx.listener(|app, _, window, cx| app.open_workspace_search(window, cx))),
            );
        if self.controller.can_ask_side() && usable >= px(240.) {
            right = right.child(
                tool_button(
                    "header-side",
                    "icons/hugeicons/message-square-plus.svg",
                    "侧聊",
                )
                .when(self.side_chat.is_some() && !self.inspector_open, |b| {
                    b.bg(cx.theme().secondary)
                })
                .on_click(cx.listener(|a, _, w, cx| {
                    if a.side_chat.is_some() && !a.inspector_open {
                        a.close_side(w, cx);
                    } else {
                        a.open_side(None, w, cx);
                    }
                })),
            );
        }
        let branch_gone = self.active_checkout_availability()
            == Some(fastvibe_core::worktree::draft::Availability::BranchGone);
        if let Some(session) = self.controller.active().filter(|_| !welcome || branch_gone) {
            let id = session.id;
            let title = session.title.clone();
            let renaming = self.renaming_header && self.renaming == Some((id, false));
            let mut left = div()
                .flex()
                .items_center()
                .min_w_0()
                .flex_1()
                .gap(px(8.))
                .child(palette::harness_mark(session.harness, px(16.), cx));
            if renaming {
                left = left.child(
                    div().min_w_0().max_w(px(280.)).flex_1().child(
                        Input::new(&self.rename_input)
                            .focus_ring(false)
                            .small()
                            .h(tokens::CONTROL_XS)
                            .px(px(4.))
                            .py_0()
                            .text_size(tokens::TEXT_BODY),
                    ),
                );
            } else {
                let max_title = (usable * 0.52).clamp(px(48.), px(360.));
                let payload = PaneDrag::Pane(self.pane_slot(), title.clone());
                left = left.child(pane_drag_handle(
                    Button::new("chat-title")
                        .focus_ring(false)
                        .ghost()
                        .compact()
                        .small()
                        .h(px(28.))
                        .mx(px(-4.))
                        .px(px(4.))
                        .min_w_0()
                        .max_w(max_title)
                        .rounded(px(6.))
                        .accessibility_label(format!("重命名会话 {title}"))
                        .tooltip(format!("{title} · 单击重命名，拖动移动窗格"))
                        .child(
                            div()
                                .truncate()
                                .min_w_0()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(title.clone()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.rename_chat_title(id, title.clone(), window, cx)
                        })),
                    payload,
                ));
            }
            left = left.child(self.session_menu(session, usable, cx));
            if let Some(worktree) = self.worktree_label(session, cx) {
                left = left.child(worktree.header(cx));
            }
            if let Some(chip) = self.pull_request_chip(cx) {
                left = left.child(chip);
            }
            if !session.archived
                && let Some(plan) = self
                    .controller
                    .view
                    .as_ref()
                    .and_then(active_plan_summary)
                    .filter(|p| p.visible_in_header())
            {
                left = left.child(self.plan_chip(width, plan, cx));
            }
            right = right
                .when(usable >= px(450.), |row| {
                    row.child(
                        tool_button(
                            "header-terminal",
                            "icons/hugeicons/command.svg",
                            "终端 · Ctrl+`",
                        )
                        .when(
                            self.terminal_panes
                                .borrow()
                                .get(&id)
                                .is_some_and(|tabs| tabs.visible),
                            |b| b.bg(cx.theme().secondary),
                        )
                        .on_click(
                            cx.listener(|app, _, window, cx| app.toggle_terminal(window, cx)),
                        ),
                    )
                })
                .when(usable >= px(400.), |row| {
                    row.child(
                        tool_button(
                            "header-files",
                            "icons/hugeicons/folder.svg",
                            "浏览工作目录文件",
                        )
                        .when(
                            self.inspector_open && self.inspector_tab == InspectorTab::Files,
                            |b| b.bg(cx.theme().secondary),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_header_panel(InspectorTab::Files, cx)
                        })),
                    )
                })
                .when(usable >= px(280.), |row| {
                    row.child(
                        tool_button(
                            "header-inspector",
                            if self.inspector_open {
                                "icons/hugeicons/panel-right-close.svg"
                            } else {
                                "icons/hugeicons/panel-right-open.svg"
                            },
                            "切换右侧面板",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.inspector_open = !this.inspector_open;
                            cx.notify();
                        })),
                    )
                });
            content = content.child(left);
        } else {
            let title = "新会话";
            content = content.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(pane_drag_handle(
                        div()
                            .id("welcome-pane-title")
                            .flex()
                            .items_center()
                            .w_auto()
                            .flex_none()
                            .h(px(28.))
                            .px(px(4.))
                            .text_size(px(13.))
                            .text_color(cx.theme().muted_foreground)
                            .cursor(CursorStyle::OpenHand)
                            .aria_label("新会话，拖动移动窗格")
                            .child(title),
                        PaneDrag::Pane(self.pane_slot(), title.to_owned()),
                    ))
                    .flex(),
            );
        }
        let target = cx.weak_entity();
        right = right.child(
            tool_button(
                "header-split",
                "icons/hugeicons/split-right.svg",
                "拆分窗格",
            )
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                split_items(menu, &target, None, cx)
            }),
        );
        if self.has_split_panes() {
            right = right.child(
                tool_button("header-close-pane", "icons/hugeicons/close.svg", "关闭窗格")
                    .on_click(cx.listener(|app, _, window, cx| app.close_own_pane(window, cx))),
            );
        } else if !welcome {
            right = right.child(
                tool_button("header-leave", "icons/hugeicons/close.svg", "离开会话").on_click(
                    cx.listener(|app, _, window, cx| {
                        if let Some(project) = app.controller.snapshot.active_project {
                            app.select_project(project, window, cx);
                        }
                    }),
                ),
            );
        }
        content = content.child(right);
        TitleBar::new()
            .h(MAIN_HEADER_HEIGHT)
            .bg(cx.theme().background)
            .border_b_0()
            .pl(inset)
            .pr(px(12.))
            .child(content)
    }

    fn open_chat_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self
            .controller
            .active()
            .map(|s| s.working_directory.clone())
        else {
            return;
        };
        let launch = cx.background_executor().spawn(async move {
            anyhow::ensure!(folder.is_dir(), "工作目录不存在");
            let result = std::process::Command::new("/usr/bin/open")
                .args(["-a", "Terminal", "--"])
                .arg(folder)
                .output()?;
            anyhow::ensure!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr).trim()
            );
            anyhow::Ok(())
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Err(error) = launch.await {
                let _ = weak.update_in(cx, |app, window, cx| {
                    app.report(format!("无法打开终端：{error}"), window, cx)
                });
            }
        })
        .detach();
    }

    fn show_header_panel(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.inspector_open = !self.inspector_open || self.inspector_tab != tab;
        self.inspector_tab = tab;
        cx.notify();
    }

    fn rename_chat_title(
        &mut self,
        id: Uuid,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session != Some(id) {
            return;
        }
        self.begin_rename(id, false, title, window, cx);
        self.renaming_header = true;
        cx.defer_in(window, move |this, window, cx| {
            if this.renaming_header && this.renaming == Some((id, false)) {
                this.rename_input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            }
        });
    }

    fn session_menu(
        &self,
        session: &Session,
        usable: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = session.id;
        let pinned = session.pinned;
        let busy = session.state.is_active();
        let failed = session.state == fastvibe_core::harness::RunState::Failed;
        let can_archive = self.controller.session_closing(id).is_none()
            && !self.controller.preparing_checkout(id)
            && !session.checkout_pending();
        let availability = self.active_checkout_availability();
        let checkout_gone =
            availability == Some(fastvibe_core::worktree::draft::Availability::BranchGone);
        let removable_worktree = session.checkout.is_some()
            && availability == Some(fastvibe_core::worktree::draft::Availability::Present);
        let removing_blocked = busy
            || self.controller.preparing_checkout(id)
            || self.controller.has_running_side_chat(id);
        let title = session.title.clone();
        let folder = session.working_directory.clone();
        let latest_run = self
            .controller
            .view
            .as_ref()
            .and_then(|v| v.runs.last())
            .map(|r| r.run_id);
        let has_worktree = session.checkout.is_some();
        let running = self.controller.active_run().map(|(id, r)| (id, r.stopping));
        let details = if session.model.as_str() == "default" {
            session.harness.label().to_owned()
        } else {
            format!("{} · {}", session.harness.label(), session.model)
        };
        let target = cx.weak_entity();
        tool_button(
            "header-session-menu",
            "icons/hugeicons/more-horizontal.svg",
            "会话菜单",
        )
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu: PopupMenu, _, cx| {
            let mut keys = MenuKeys::default();
            let fork = target.upgrade().and_then(|pane| {
                let controller = &pane.read(cx).controller;
                controller
                    .repo
                    .latest_forkable_run_id(id)
                    .ok()
                    .flatten()
                    .map(|run| (run, !controller.forking(id)))
            });
            menu = menu.min_w(px(240.)).label(details.clone()).separator();
            if let Some((run, stopping)) = running {
                let stop = target.clone();
                menu = menu
                    .item(keys.item(
                        "停止生成",
                        app_icon("icons/hugeicons/square.svg"),
                        Shortcut::Stop,
                        !stopping,
                        move |_, window, cx| {
                            let _ = stop.update(cx, |app, cx| {
                                if let Err(e) = app.controller.stop(run) {
                                    app.report(e, window, cx);
                                }
                                cx.notify();
                            });
                        },
                    ))
                    .separator();
            } else if failed && let Some(run) = latest_run {
                let retry = target.clone();
                menu = menu
                    .item(keys.item(
                        "重试",
                        app_icon("icons/hugeicons/refresh.svg"),
                        Shortcut::Letter("t"),
                        can_archive,
                        move |_, window, cx| {
                            let _ = retry
                                .update(cx, |app, cx| app.retry_session_turn(id, run, window, cx));
                        },
                    ))
                    .separator();
            }
            let find = target.clone();
            menu = menu.item(
                PopupMenuItem::new(if cfg!(target_os = "macos") {
                    "在会话中查找 · ⌘F"
                } else {
                    "在会话中查找 · Ctrl+F"
                })
                .icon(app_icon("icons/hugeicons/search.svg"))
                .on_click(move |_, window, cx| {
                    let _ = find.update(cx, |app, cx| app.open_find(window, cx));
                }),
            );
            let pin = target.clone();
            let rename = target.clone();
            let current = title.clone();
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
                        let _ = pin.update(cx, |app, cx| app.toggle_pin(id, !pinned, window, cx));
                    },
                ))
                .item(keys.item(
                    "重命名",
                    app_icon("icons/hugeicons/pencil-edit.svg"),
                    Shortcut::Letter("r"),
                    true,
                    move |_, window, cx| {
                        let _ = rename.update(cx, |app, cx| {
                            app.rename_chat_title(id, current.clone(), window, cx)
                        });
                    },
                ));
            if let Some((run, available)) = fork {
                let pane = target.clone();
                menu = keys.fork_items(
                    menu,
                    "从此处分叉",
                    has_worktree,
                    can_archive && available,
                    move |location, window, cx| {
                        let _ = pane.update(cx, |app, cx| {
                            app.fork_chat_through(
                                id,
                                run,
                                location,
                                ForkFeedback::Notification,
                                window,
                                cx,
                            )
                        });
                    },
                );
            }
            menu = menu
                .separator()
                .item(keys.reveal_folder(folder.clone()))
                .item(
                    PopupMenuItem::new("复制会话 ID")
                        .icon(app_icon("icons/hugeicons/copy.svg"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()))
                        }),
                );
            if checkout_gone {
                let pane = target.clone();
                menu = menu.item(
                    PopupMenuItem::new("更改会话工作目录…")
                        .icon(app_icon("icons/hugeicons/folder.svg"))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = pane.update(cx, |app, cx| app.choose_directory(window, cx));
                        }),
                );
            }
            let pane = target.clone();
            menu = menu.item(keys.item(
                "打开终端",
                app_icon("icons/hugeicons/command.svg"),
                Shortcut::Terminal,
                true,
                move |_, window, cx| {
                    let _ = pane.update(cx, |app, cx| {
                        if app.controller.snapshot.active_session == Some(id) {
                            app.show_terminal(window, cx);
                        }
                    });
                },
            ));
            if usable < px(400.) {
                let files = target.clone();
                menu = menu.item(
                    PopupMenuItem::new("浏览工作目录文件")
                        .icon(app_icon("icons/hugeicons/folder.svg"))
                        .on_click(move |_, _, cx| {
                            let _ = files.update(cx, |app, cx| {
                                app.show_header_panel(InspectorTab::Files, cx)
                            });
                        }),
                );
            }
            if usable < px(280.) {
                let panel = target.clone();
                menu = menu.item(
                    PopupMenuItem::new("切换右侧面板")
                        .icon(app_icon("icons/hugeicons/panel-right-open.svg"))
                        .on_click(move |_, _, cx| {
                            let _ = panel.update(cx, |app, cx| {
                                app.inspector_open = !app.inspector_open;
                                cx.notify();
                            });
                        }),
                );
            }
            if cfg!(target_os = "macos") {
                let terminal = target.clone();
                menu = menu.item(
                    PopupMenuItem::new("在系统终端打开工作目录")
                        .icon(app_icon("icons/hugeicons/command.svg"))
                        .on_click(move |_, window, cx| {
                            let _ =
                                terminal.update(cx, |app, cx| app.open_chat_terminal(window, cx));
                        }),
                );
            }
            let panel = target.clone();
            menu = menu.item(
                PopupMenuItem::new("查看会话活动")
                    .icon(app_icon("icons/hugeicons/clock.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |app, cx| {
                            app.show_header_panel(InspectorTab::Activity, cx)
                        });
                    }),
            );
            let archive = target.clone();
            if removable_worktree {
                let remove = target.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("移除工作树…")
                        .icon(app_icon("icons/hugeicons/delete.svg"))
                        .disabled(removing_blocked)
                        .on_click(move |_, window, cx| {
                            let _ = remove.update(cx, |app, cx| {
                                app.review_worktree_removals(
                                    vec![id],
                                    RemovalReason::Manual,
                                    window,
                                    cx,
                                )
                            });
                        }),
                );
            }
            menu = menu
                .separator()
                .item(keys.item(
                    "归档会话",
                    app_icon("icons/hugeicons/archive.svg"),
                    Shortcut::Letter("a"),
                    can_archive,
                    move |_, window, cx| {
                        let _ = archive
                            .update(cx, |app, cx| app.archive_sessions(vec![id], window, cx));
                    },
                ))
                .item(super::sidebar::delete_session_item(
                    &mut keys,
                    target.clone(),
                    id,
                    can_archive && !removing_blocked,
                ));
            keys.install(&menu, cx);
            menu
        })
    }
}

pub(super) fn split_items(
    mut menu: PopupMenu,
    target: &WeakEntity<App>,
    session: Option<Uuid>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(app) = target.upgrade() else {
        return menu;
    };
    let app = app.read(cx);
    let slot = app.split_anchor(session);
    let mut keys = MenuKeys::default();
    menu = menu.min_w(px(196.));
    for (direction, name, icon) in [
        (
            SplitSide::Right,
            "向右分屏",
            "icons/hugeicons/split-right.svg",
        ),
        (
            SplitSide::Below,
            "向下分屏",
            "icons/hugeicons/split-below.svg",
        ),
    ] {
        let target = target.clone();
        menu = menu.item(keys.item(
            name,
            app_icon(icon),
            Shortcut::Split {
                below: direction == SplitSide::Below,
            },
            app.can_split(slot, direction),
            move |_, window, cx| {
                let _ = target.update(cx, |app, cx| {
                    app.request_split(slot, direction, session, window, cx)
                });
            },
        ));
    }
    keys.install(&menu, cx);
    menu
}
