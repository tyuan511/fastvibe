use super::*;
use fastvibe_core::worktree::settings::{DEFAULT_TEMPLATE, SettingField, Settings};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::switch::Switch;

struct Form {
    owner: WeakEntity<App>,
    project: Uuid,
    template: Entity<InputState>,
    copy: Entity<TextareaState>,
    command: Entity<TextareaState>,
    wait: bool,
    error: Option<(Option<SettingField>, String)>,
    _on_enter: Subscription,
}

impl App {
    pub(in crate::ui) fn open_worktree_settings(
        &self,
        id: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == id && !p.scratch)
        else {
            return;
        };
        let title = format!("{} 的 Worktree 设置", project.name);
        let settings = project.worktree_settings.clone();
        let owner = cx.weak_entity();
        let panel = cx.new(|cx| {
            let template = cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(settings.branch_template)
                    .placeholder(DEFAULT_TEMPLATE)
            });
            let copy = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .auto_grow(3, 6)
                    .placeholder(".env")
                    .default_value(settings.copy.join("\n"))
            });
            let command = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .auto_grow(2, 5)
                    .placeholder("pnpm install")
                    .default_value(settings.setup.unwrap_or_default())
            });
            let on_enter = cx.subscribe_in(&template, w, |form: &mut Form, _, e, w, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = e {
                    form.save(w, cx);
                }
            });
            Form {
                owner,
                project: id,
                template,
                copy,
                command,
                wait: settings.wait,
                error: None,
                _on_enter: on_enter,
            }
        });
        let focus = panel.read(cx).template.clone();
        w.open_dialog(cx, move |dialog, w, cx| {
            let form = panel.clone();
            dialog
                .title(title.clone())
                .width(px(480.).min(w.viewport_size().width - px(24.)))
                .close_button(false)
                .child(panel.clone())
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            Button::new("worktree-settings-cancel")
                                .focus_ring(false)
                                .small()
                                .outline()
                                .h(px(30.))
                                .label("取消")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("worktree-settings-save")
                                .focus_ring(false)
                                .small()
                                .primary()
                                .h(px(30.))
                                .label("保存")
                                .on_click(move |_, w, cx| form.update(cx, |p, cx| p.save(w, cx))),
                        )
                        .text_color(cx.theme().foreground),
                )
        });
        w.defer(cx, move |w, cx| focus.update(cx, |i, cx| i.focus(w, cx)));
    }
}

impl Form {
    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings {
            branch_template: self.template.read(cx).value().to_string(),
            copy: self
                .copy
                .read(cx)
                .value()
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            setup: Some(self.command.read(cx).value().to_string()),
            wait: self.wait,
        };
        let result = self.owner.update(cx, |app, cx| {
            app.controller
                .repo
                .set_worktree_settings(self.project, settings)?;
            app.controller.refresh()?;
            app.checkout_panel = None;
            app.worktrees_changed(w, cx);
            cx.notify();
            anyhow::Ok(())
        });
        match result {
            Ok(Ok(())) => w.close_dialog(cx),
            Ok(Err(e)) => {
                let field = e.downcast_ref::<SettingField>().copied();
                self.error = Some((field, e.root_cause().to_string()));
                match field {
                    Some(SettingField::Branch) => self.template.update(cx, |i, cx| i.focus(w, cx)),
                    Some(SettingField::Copy) => self.copy.update(cx, |i, cx| i.focus(w, cx)),
                    Some(SettingField::Setup) => self.command.update(cx, |i, cx| i.focus(w, cx)),
                    None => {}
                }
            }
            Err(_) => return,
        }
        cx.notify();
    }
}
impl Render for Form {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field_error = |field: Option<SettingField>| {
            self.error
                .as_ref()
                .filter(|(place, _)| *place == field)
                .map(|(_, message)| {
                    div()
                        .mt(px(6.))
                        .text_size(px(12.))
                        .text_color(cx.theme().danger)
                        .child(message.clone())
                })
        };
        let label = |s: &'static str| {
            div()
                .mt(px(16.))
                .mb(px(6.))
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(13.))
                .child(s)
        };
        let hint = |s: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .text_size(px(12.))
                .line_height(px(18.))
                .child(s)
        };
        let mono = cx.theme().mono_font_family.clone();
        div()
            .id("worktree-settings-fields")
            .max_h((w.viewport_size().height - px(160.)).max(px(120.)))
            .overflow_y_scroll()
            .child(hint("设置这个项目的新会话如何命名分支和准备工作树。"))
            .child(label("分支名"))
            .child(
                Input::new(&self.template)
                    .focus_ring(false)
                    .aria_label("分支名模板")
                    .h(px(34.))
                    .font_family(mono.clone()),
            )
            .child(
                hint("{slug} 取自首条消息，{type} 表示改动类型，{issue} 表示关联的工单号。")
                    .mt(px(6.)),
            )
            .children(field_error(Some(SettingField::Branch)))
            .child(label("要复制的文件"))
            .child(
                Textarea::new(&self.copy)
                    .aria_label("要复制的文件")
                    .min_h(px(72.))
                    .font_family(mono.clone()),
            )
            .child(hint("每行一个相对项目的路径。项目中的 .worktreeinclude 也会读取。").mt(px(6.)))
            .children(field_error(Some(SettingField::Copy)))
            .child(label("初始化命令"))
            .child(
                Textarea::new(&self.command)
                    .aria_label("初始化命令")
                    .min_h(px(52.))
                    .font_family(mono),
            )
            .child(hint("在每个新工作树里运行，例如安装依赖。留空可跳过。").mt(px(6.)))
            .children(field_error(Some(SettingField::Setup)))
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("第一条消息等准备完成"),
                            )
                            .child(hint("文件复制和初始化命令完成后，助手才开始工作。")),
                    )
                    .child(
                        Switch::new("worktree-setup-wait")
                            .focus_ring(false)
                            .checked(self.wait)
                            .on_click(cx.listener(|p, value, _, cx| {
                                p.wait = *value;
                                cx.notify();
                            })),
                    ),
            )
            .children(field_error(None))
    }
}
