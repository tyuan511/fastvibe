use super::workspace::{empty, subtitle, subtle};
use super::*;
use fastvibe_core::repository::{Cadence, Routine};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::Selectable;
use std::cell::Cell;
use std::rc::Rc;

impl App {
    pub(super) fn start_routine_timer(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                if weak
                    .update_in(cx, |this, window, cx| {
                        let now = chrono::Local::now().timestamp_millis();
                        match this.controller.repo.due_routines(now) {
                            Ok(ids) => {
                                for id in ids {
                                    this.run_routine(id, true, window, cx)
                                }
                            }
                            Err(error) => this.report(error, window, cx),
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
            }
        })
        .detach();
    }

    fn run_routine(
        &mut self,
        id: Uuid,
        scheduled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.controller.repo.launch_routine(
            id,
            chrono::Local::now().timestamp_millis(),
            scheduled,
        );
        match result {
            Ok(Some(launch)) => {
                match self
                    .controller
                    .submit_for(launch.session_id, &launch.prompt)
                {
                    Ok((id, rx)) => self.watch_run(id, rx, window, cx),
                    Err(e) => {
                        let _ = self.controller.refresh();
                        self.report(e, window, cx)
                    }
                }
                self.refresh_page_data(cx);
                cx.notify()
            }
            Ok(None) if !scheduled => self.report("任务或项目已不可用", window, cx),
            Ok(None) => {}
            Err(e) => self.report(e, window, cx),
        }
    }
    pub(super) fn routines_page(&self, cx: &Context<Self>) -> Div {
        let has_project = self
            .controller
            .snapshot
            .projects
            .iter()
            .any(|p| !p.archived && !p.scratch);
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .justify_between()
            .child(subtitle(
                "在 FastVibe 运行期间，按计划在项目中开启新会话。",
                cx,
            ))
            .child(
                Button::new("add-routine")
                    .focus_ring(false)
                    .small()
                    .primary()
                    .label(if has_project {
                        "新建例行任务"
                    } else {
                        "添加项目"
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if has_project {
                            this.edit_routine(None, w, cx)
                        } else {
                            this.add_project(w, cx)
                        }
                    })),
            );
        let mut list = div()
            .mt_5()
            .rounded(px(12.))
            .border_1()
            .border_color(cx.theme().border);
        if self.workspace.routines.is_empty() {
            list = list.child(empty(
                "尚无例行任务",
                "为重复执行的工作选择项目、提示词和间隔。",
                cx,
            ));
        }
        for routine in &self.workspace.routines {
            let id = routine.id;
            let enabled = routine.enabled;
            let project = self
                .controller
                .snapshot
                .projects
                .iter()
                .find(|p| p.id == routine.project_id);
            let next = chrono::DateTime::from_timestamp_millis(routine.next_ms)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let status = if project.is_some_and(|p| p.archived) {
                "项目已归档".into()
            } else if enabled {
                format!("下次 {next}")
            } else {
                "已暂停".into()
            };
            let weak = cx.weak_entity();
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .min_h(px(56.))
                .child(
                    app_icon("icons/hugeicons/clock.svg")
                        .size(px(16.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(routine.name.clone()),
                        )
                        .child(subtle(
                            format!(
                                "{} · {} · {status}",
                                project.map_or("", |p| p.name.as_str()),
                                routine.cadence.label()
                            ),
                            cx,
                        )),
                );
            if let Some(session) = routine.last_session {
                row = row.child(
                    Button::new(SharedString::from(format!("routine-chat-{id}")))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("最近会话")
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.select_session(session, w, cx)),
                        ),
                );
            }
            row = row.child(
                Button::new(SharedString::from(format!("routine-menu-{id}")))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .accessibility_label("任务操作")
                    .icon(app_icon("icons/hugeicons/more-horizontal.svg").size(px(16.)))
                    .dropdown_menu(move |menu, _, _| {
                        let run = weak.clone();
                        let edit = weak.clone();
                        let toggle = weak.clone();
                        let delete = weak.clone();
                        menu.item(PopupMenuItem::new("立即运行").on_click(move |_, w, cx| {
                            let _ = run.update(cx, |this, cx| this.run_routine(id, false, w, cx));
                        }))
                        .item(PopupMenuItem::new("编辑").on_click(move |_, w, cx| {
                            let _ = edit.update(cx, |this, cx| this.edit_routine(Some(id), w, cx));
                        }))
                        .item(
                            PopupMenuItem::new(if enabled { "暂停" } else { "恢复" }).on_click(
                                move |_, w, cx| {
                                    let _ = toggle.update(cx, |this, cx| {
                                        if let Err(e) = this.controller.repo.enable_routine(
                                            id,
                                            !enabled,
                                            chrono::Local::now().timestamp_millis(),
                                        ) {
                                            this.report(e, w, cx)
                                        }
                                        this.refresh_page_data(cx);
                                        cx.notify()
                                    });
                                },
                            ),
                        )
                        .separator()
                        .item(PopupMenuItem::new("删除任务…").on_click(move |_, w, cx| {
                            let _ = delete
                                .update(cx, |this, cx| this.confirm_delete_routine(id, w, cx));
                        }))
                    }),
            );
            list = list.child(row);
        }
        div().child(head).child(list)
    }

    pub(super) fn open_routine_from_search(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.controller.repo.routines() {
            Ok(routines) if routines.iter().any(|routine| routine.id == id) => {
                self.workspace.routines = routines;
                self.edit_routine(Some(id), window, cx);
            }
            Ok(_) => self.report("例程已删除", window, cx),
            Err(error) => self.report(error, window, cx),
        }
    }

    fn edit_routine(&self, id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        let existing = id.and_then(|id| self.workspace.routines.iter().find(|r| r.id == id));
        let projects: Vec<_> = self
            .controller
            .snapshot
            .projects
            .iter()
            .filter(|p| !p.archived && !p.scratch)
            .cloned()
            .collect();
        let Some(initial) = existing
            .map(|r| r.project_id)
            .or(self.controller.snapshot.active_project)
            .filter(|id| projects.iter().any(|p| p.id == *id))
            .or_else(|| projects.first().map(|p| p.id))
        else {
            return;
        };
        let project = Rc::new(Cell::new(initial));
        let cadence = Rc::new(Cell::new(existing.map_or(Cadence::Daily, |r| r.cadence)));
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("任务名称")
                .default_value(existing.map(|r| r.name.clone()).unwrap_or_default())
        });
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每次运行时发送的提示词")
                .auto_grow(3, 8)
                .default_value(existing.map(|r| r.prompt.clone()).unwrap_or_default())
        });
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let selected = project.get();
            let name_for_save = name.clone();
            let prompt_for_save = prompt.clone();
            let selected_project = project.clone();
            let selected_cadence = cadence.clone();
            let weak = weak.clone();
            let project_options = projects.clone();
            let selected_for_menu = project.clone();
            let project_menu = Button::new("routine-project")
                .focus_ring(false)
                .small()
                .label(
                    projects
                        .iter()
                        .find(|p| p.id == selected)
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                )
                .dropdown_menu(move |mut menu, _, _| {
                    for p in &project_options {
                        let id = p.id;
                        let selection = selected_for_menu.clone();
                        menu = menu.item(PopupMenuItem::new(p.name.clone()).on_click(
                            move |_, w, _| {
                                selection.set(id);
                                w.refresh()
                            },
                        ));
                    }
                    menu
                });
            let mut intervals = div().flex().gap_1();
            for (i, c) in [Cadence::Hourly, Cadence::Daily, Cadence::Weekly]
                .into_iter()
                .enumerate()
            {
                let cadence = cadence.clone();
                intervals = intervals.child(
                    Button::new(("routine-period", i))
                        .focus_ring(false)
                        .small()
                        .ghost()
                        .selected(cadence.get() == c)
                        .label(c.label())
                        .on_click(move |_, w, _| {
                            cadence.set(c);
                            w.refresh()
                        }),
                );
            }
            dialog
                .title(if id.is_some() {
                    "编辑例行任务"
                } else {
                    "新建例行任务"
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(subtle("名称", cx))
                        .child(Input::new(&name).focus_ring(false))
                        .child(subtle("项目", cx))
                        .child(project_menu)
                        .child(subtle("运行间隔", cx))
                        .child(intervals)
                        .child(subtle("任务内容", cx))
                        .child(Textarea::new(&prompt)),
                )
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("routine-cancel")
                                .focus_ring(false)
                                .ghost()
                                .label("取消")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("routine-save")
                                .focus_ring(false)
                                .primary()
                                .label("保存")
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        match this.controller.repo.save_routine(
                                            id,
                                            selected_project.get(),
                                            &name_for_save.read(cx).value(),
                                            &prompt_for_save.read(cx).value(),
                                            selected_cadence.get(),
                                            chrono::Local::now().timestamp_millis(),
                                        ) {
                                            Ok(_) => {
                                                w.close_dialog(cx);
                                                this.refresh_page_data(cx);
                                                cx.notify()
                                            }
                                            Err(e) => this.report(e, w, cx),
                                        }
                                    });
                                }),
                        ),
                )
        });
    }
    fn confirm_delete_routine(&self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let name = self
            .workspace
            .routines
            .iter()
            .find(|r| r.id == id)
            .map(|Routine { name, .. }| name.clone())
            .unwrap_or_default();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("删除例行任务")
                .child(format!("删除「{name}」？已创建的会话会保留。"))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("keep-routine")
                                .focus_ring(false)
                                .ghost()
                                .label("取消")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("delete-routine")
                                .focus_ring(false)
                                .danger()
                                .label("删除")
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        match this.controller.repo.delete_routine(id) {
                                            Ok(()) => {
                                                w.close_dialog(cx);
                                                this.refresh_page_data(cx);
                                                cx.notify()
                                            }
                                            Err(e) => this.report(e, w, cx),
                                        }
                                    });
                                }),
                        ),
                )
        });
    }
}
