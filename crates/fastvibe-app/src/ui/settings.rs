//! Settings share the workspace shell and history with the rest of the app.
use super::workspace::subtle;
use super::*;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::Selectable;

mod archive;
mod modal;
mod search;
pub(super) use modal::SettingsModal;
pub(super) use search::SearchState;
use search::{Setting, Target};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SettingsSection {
    #[default]
    General,
    Appearance,
    Models,
    Data,
    Archived,
    Shortcuts,
}
impl SettingsSection {
    pub(super) const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Models,
        Self::Data,
        Self::Archived,
        Self::Shortcuts,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Appearance => "外观",
            Self::Models => "模型与代理",
            Self::Data => "数据",
            Self::Archived => "已归档会话",
            Self::Shortcuts => "键盘快捷键",
        }
    }
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::General => "icons/hugeicons/settings.svg",
            Self::Appearance => "icons/hugeicons/laptop.svg",
            Self::Models => "icons/hugeicons/layers.svg",
            Self::Data => "icons/hugeicons/folder.svg",
            Self::Archived => "icons/hugeicons/archive.svg",
            Self::Shortcuts => "icons/hugeicons/command.svg",
        }
    }
}

impl App {
    fn change_text_size(&mut self, size: TextSize, w: &mut Window, cx: &mut Context<Self>) {
        if size == self.controller.text_size() {
            return;
        }
        if let Err(e) = self.controller.set_text_size(size) {
            self.report(e, w, cx);
            return;
        }
        self.scroller.update(cx, |s, cx| s.remeasure(cx));
        for peer in self.panes.peers() {
            peer.update(cx, |pane, cx| {
                pane.scroller.update(cx, |s, cx| s.remeasure(cx));
                cx.notify();
            });
        }
        cx.notify();
    }

    fn settings_page(
        &self,
        width: Pixels,
        navigation: &[FocusHandle; SettingsSection::ALL.len()],
        cx: &Context<Self>,
    ) -> Div {
        let section = self.workspace.settings;
        let narrow = width < px(650.);
        let value = self.workspace.settings_search.value(cx);
        let results = self.settings_results(&value);
        let searching = results.is_some();
        let mut items = div()
            .flex()
            .gap_0p5()
            .when(narrow, |items| items.flex_wrap())
            .when(!narrow, |items| items.flex_col());
        for (i, item) in SettingsSection::ALL.into_iter().enumerate() {
            let count = results.as_ref().map_or(0, |results| results.count(item));
            items = items.child(
                Button::new(("settings-section", i))
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .track_focus(&navigation[i])
                    .selected(!searching && item == section)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(app_icon(item.icon()).size(px(15.)))
                            .child(div().flex_1().child(item.label()))
                            .when(count > 0, |row| row.child(subtle(count.to_string(), cx)))
                            .when(searching && count == 0, |row| row.opacity(0.42)),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.choose_settings_section(item, w, cx);
                    })),
            );
        }
        let nav = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .pl(px(12.))
            .pr(px(10.))
            .pb(px(12.))
            .pt(px(16.))
            .bg(cx.theme().sidebar)
            .border_color(cx.theme().border)
            .when(narrow, |nav| nav.w_full().border_b_1())
            .when(!narrow, |nav| nav.w(px(236.)).border_r_1())
            .child(
                div()
                    .px(px(6.))
                    .pt(px(2.))
                    .pb(px(4.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("设置"),
            )
            .children(self.settings_search_input(&navigation[section as usize], cx))
            .child(
                div()
                    .id("settings-section-list")
                    .when(!narrow, |list| list.flex_1().min_h_0())
                    .overflow_y_scrollbar()
                    .child(items),
            );
        let content = match results {
            Some(results) => self.settings_result_page(results, cx),
            None => self.settings_content(section, cx),
        };
        let content = div()
            .id("settings-content")
            .min_w_0()
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.workspace.settings_search.scroll)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(640.))
                    .px(px(if width < px(836.) { 16. } else { 32. }))
                    .pt(px(if width < px(836.) { 36. } else { 40. }))
                    .pb(px(48.))
                    .child(content),
            )
            .vertical_scrollbar(&self.workspace.settings_search.scroll);
        div()
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .flex()
            .when(narrow, |layout| layout.flex_col())
            .child(nav)
            .child(content)
    }

    fn settings_content(&self, section: SettingsSection, cx: &Context<Self>) -> Div {
        let mut card = settings_card(cx);
        match section {
            SettingsSection::General => {
                let selected = self.controller.send_key();
                let mut group = div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(cx.theme().muted);
                for mode in [SendKey::Enter, SendKey::ModEnter] {
                    group = group.child(
                        Button::new(mode.send_shortcut())
                            .focus_ring(false)
                            .small()
                            .compact()
                            .ghost()
                            .selected(mode == selected)
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .label(mode.send_shortcut())
                            .on_click(cx.listener(move |app, _, w, cx| {
                                if let Err(e) = app.controller.set_send_key(mode) {
                                    app.report(e, w, cx);
                                }
                                for peer in app.panes.peers() {
                                    peer.update(cx, |p, cx| {
                                        p.update_draft_placeholder(w, cx);
                                        cx.notify();
                                    });
                                }
                                app.update_draft_placeholder(w, cx);
                                cx.notify();
                            })),
                    );
                }
                card = card.child(self.builtin_setting(Setting::Send, group, cx));
            }
            SettingsSection::Appearance => {
                let mut group = div().flex().items_center().flex_wrap().gap_1();
                for (i, (pref, label)) in [
                    (ThemePreference::System, "跟随系统"),
                    (ThemePreference::Light, "浅色"),
                    (ThemePreference::Dark, "深色"),
                ]
                .into_iter()
                .enumerate()
                {
                    group = group.child(
                        Button::new(("settings-theme", i))
                            .focus_ring(false)
                            .small()
                            .ghost()
                            .selected(pref == self.theme_preference)
                            .label(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_theme_preference(pref, window, cx)
                            })),
                    );
                }
                card = card.child(self.builtin_setting(Setting::Theme, group, cx));
                let selected = self.controller.text_size();
                let mut sizes = div()
                    .flex()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(cx.theme().muted);
                for (size, label) in TextSize::ALL.into_iter().zip(["小", "默认", "大"]) {
                    sizes = sizes.child(
                        Button::new(("chat-text-size", size as usize))
                            .focus_ring(false)
                            .small()
                            .compact()
                            .ghost()
                            .selected(selected == size)
                            .h(px(26.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .label(label)
                            .accessibility_label(format!("文字大小，{label}"))
                            .on_click(
                                cx.listener(move |app, _, w, cx| app.change_text_size(size, w, cx)),
                            ),
                    );
                }
                card = card
                    .child(self.builtin_setting(Setting::TextSize, sizes, cx))
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(self.message_markdown(
                                "text-size-preview".into(),
                                "我会先阅读 `README.md`，然后运行测试。",
                                false,
                                transcript::Prose::Reply(selected),
                                cx,
                            )),
                    );
                let welcome = self.workspace.serif_welcome;
                card = card.child(
                    self.builtin_setting(
                        Setting::WelcomeFont,
                        Button::new("welcome-font")
                            .focus_ring(false)
                            .small()
                            .ghost()
                            .label(if welcome { "衬线体" } else { "无衬线体" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                match this
                                    .controller
                                    .repo
                                    .set_preference_value("serif_welcome", &!welcome)
                                {
                                    Ok(()) => {
                                        this.workspace.serif_welcome = !welcome;
                                        cx.notify()
                                    }
                                    Err(e) => this.report(e, window, cx),
                                }
                            })),
                        cx,
                    ),
                );
            }
            SettingsSection::Models => {
                for h in self.controller.registry.list() {
                    let id = h.id();
                    card =
                        card.child(
                            self.setting_anchor(
                                Target::Harness(id),
                                settings_row(
                                    &h.display_name(),
                                    &self.model_catalog_description(id),
                                    Button::new(SharedString::from(format!(
                                        "refresh-catalog-{}",
                                        id.key()
                                    )))
                                    .focus_ring(false)
                                    .small()
                                    .ghost()
                                    .label("刷新")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.refresh_model_catalog(id, window, cx)
                                    })),
                                    cx,
                                ),
                                cx,
                            ),
                        );
                }
            }
            SettingsSection::Data => {
                let path = data_path();
                let label = path.display().to_string();
                let (title, _, _) = Setting::Database.copy();
                card = card
                    .child(
                        self.setting_anchor(
                            Target::BuiltIn(Setting::Database),
                            settings_row(
                                title,
                                &label,
                                Button::new("settings-db")
                                    .focus_ring(false)
                                    .small()
                                    .ghost()
                                    .label("显示位置")
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                                cx,
                            ),
                            cx,
                        ),
                    )
                    .child(
                        self.builtin_setting(
                            Setting::ArchiveLink,
                            Button::new("settings-archived")
                                .focus_ring(false)
                                .small()
                                .ghost()
                                .label("查看归档")
                                .on_click(
                                    cx.listener(|this, _, w, cx| {
                                        this.open_archived_settings(w, cx)
                                    }),
                                ),
                            cx,
                        ),
                    );
            }
            SettingsSection::Archived => return self.archived_settings(cx),
            SettingsSection::Shortcuts => {
                let keys = self.controller.send_key();
                card = card.child(
                    self.builtin_setting(
                        Setting::AllShortcuts,
                        Button::new("settings-all-shortcuts")
                            .focus_ring(false)
                            .small()
                            .ghost()
                            .label("查看快捷键")
                            .on_click(cx.listener(|a, _, w, cx| a.open_shortcuts(w, cx))),
                        cx,
                    ),
                );
                for (setting, key) in [
                    (Setting::SendOrQueue, keys.send_shortcut()),
                    (Setting::Steer, keys.steer_shortcut()),
                    (Setting::Newline, keys.newline_shortcut()),
                ] {
                    card =
                        card.child(self.builtin_setting(setting, palette::kbd_chip(key, cx), cx));
                }
            }
        }
        div()
            .child(settings_title(section.label()))
            .child(div().mt(px(24.)).child(card))
    }

    fn builtin_setting(
        &self,
        setting: Setting,
        control: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let (title, detail, _) = setting.copy();
        self.setting_anchor(
            Target::BuiltIn(setting),
            settings_row(title, detail, control, cx),
            cx,
        )
    }

    fn model_catalog_description(&self, id: HarnessId) -> String {
        self.controller
            .catalog_errors()
            .get(&id)
            .cloned()
            .unwrap_or_else(|| {
                let count = self.controller.catalogs().get(&id).map_or(0, Vec::len);
                format!("{count} 个可用模型")
            })
    }

    pub(super) fn refresh_model_catalog(
        &mut self,
        id: HarnessId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(harness) = self.controller.registry.get(id) else {
            return;
        };
        let receiver = harness.discover_models();
        cx.spawn_in(window, async move |weak, cx| {
            let result = receiver.recv().await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = weak.update(cx, |this, cx| {
                this.controller.catalog_result(id, result);
                cx.notify();
            });
        })
        .detach();
    }
}

fn settings_title(title: &'static str) -> Div {
    div()
        .text_size(px(24.))
        .line_height(px(30.))
        .font_weight(FontWeight::MEDIUM)
        .child(title)
}

fn settings_card(cx: &Context<App>) -> Div {
    div()
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(cx.theme().border)
        .overflow_hidden()
}

fn settings_group_title(label: &'static str, count: usize, cx: &Context<App>) -> Div {
    div()
        .mb_2()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .child(subtle(count.to_string(), cx))
}

fn settings_row(
    label: &str,
    description: &str,
    control: impl IntoElement,
    cx: &Context<App>,
) -> Div {
    let mut text = div().min_w_0().flex_1().child(
        div()
            .font_weight(FontWeight::MEDIUM)
            .child(label.to_owned()),
    );
    if !description.is_empty() {
        text = text.child(subtle(description, cx));
    }
    div()
        .min_h(px(50.))
        .px(px(14.))
        .py_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(text)
        .child(control)
}
