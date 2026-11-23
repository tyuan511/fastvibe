use super::*;
use gpui_kit::component::FocusableExt;

mod matching;
use matching::Query;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Setting {
    Send,
    Theme,
    TextSize,
    WelcomeFont,
    Database,
    ArchiveLink,
    AllShortcuts,
    SendOrQueue,
    Steer,
    Newline,
}

impl Setting {
    pub(super) fn copy(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Send => (
                "发送消息",
                "选择在对话、引用回复和侧聊中发送消息的组合键。",
                "Send message Enter keyboard",
            ),
            Self::Theme => (
                "配色方案",
                "为整个工作区选择外观。",
                "主题 深色 浅色 跟随系统 theme appearance dark light system",
            ),
            Self::TextSize => (
                "文字大小",
                "调整会话正文和输入框的字号。",
                "字体 缩放 font text size",
            ),
            Self::WelcomeFont => (
                "欢迎页标题",
                "选择新会话问候语的字体。",
                "欢迎 衬线体 welcome title serif font",
            ),
            Self::Database => (
                "本地数据库",
                "",
                "存储 路径 database SQLite storage data path",
            ),
            Self::ArchiveLink => (
                "已归档内容",
                "查看和恢复项目或会话。",
                "archive archived restore",
            ),
            Self::AllShortcuts => (
                "全部快捷键",
                "按操作名称或按键搜索。",
                "keyboard shortcuts hotkeys",
            ),
            Self::SendOrQueue => ("发送消息或加入队列", "", "send message queue keyboard"),
            Self::Steer => ("立即跟进", "", "steer follow up keyboard"),
            Self::Newline => ("输入框内换行", "", "newline keyboard"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    BuiltIn(Setting),
    Harness(HarnessId),
    ArchivedChat(Uuid),
    ArchivedProject(Uuid),
}

struct Entry {
    target: Target,
    title: String,
    detail: String,
    keywords: String,
}

impl Entry {
    fn new(
        target: Target,
        title: impl Into<String>,
        detail: impl Into<String>,
        keywords: impl Into<String>,
    ) -> Self {
        Self {
            target,
            title: title.into(),
            detail: detail.into(),
            keywords: keywords.into(),
        }
    }

    fn builtin(setting: Setting) -> Self {
        let (title, detail, keywords) = setting.copy();
        Self::new(Target::BuiltIn(setting), title, detail, keywords)
    }
}

pub(super) struct Results<'a> {
    query: Query<'a>,
    groups: Vec<(SettingsSection, Vec<Entry>)>,
}

impl Results<'_> {
    pub(super) fn count(&self, section: SettingsSection) -> usize {
        self.groups
            .iter()
            .find(|(group, _)| *group == section)
            .map_or(0, |(_, rows)| rows.len())
    }
}

#[derive(Default)]
pub(in crate::ui) struct SearchState {
    input: Option<Entity<InputState>>,
    _changes: Option<Subscription>,
    pub(super) scroll: ScrollHandle,
    target: Option<Target>,
    pending_scroll: bool,
    flash: Option<Task<()>>,
}

impl SearchState {
    pub(super) fn value(&self, cx: &gpui_kit::App) -> SharedString {
        self.input
            .as_ref()
            .map(|input| input.read(cx).value())
            .unwrap_or_default()
    }

    fn clear_target(&mut self) {
        self.target = None;
        self.pending_scroll = false;
        self.flash = None;
    }
}

impl App {
    pub(in crate::ui) fn prepare_settings_search(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.settings_search.input.is_none() {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder("搜索设置"));
            self.workspace.settings_search._changes =
                Some(cx.subscribe_in(&input, w, |app, input, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let state = &mut app.workspace.settings_search;
                        if !input.read(cx).value().trim().is_empty() {
                            state.clear_target();
                        }
                        if state.target.is_none() {
                            state.scroll.set_offset(Point::default());
                        }
                        cx.notify();
                    }
                }));
            self.workspace.settings_search.input = Some(input);
        }
        self.choose_settings_section(self.workspace.settings, w, cx);
    }

    pub(in crate::ui) fn focus_settings_search(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(input) = &self.workspace.settings_search.input else {
            return false;
        };
        input.update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        true
    }

    pub(super) fn settings_search_input(
        &self,
        return_focus: &FocusHandle,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let input = self.workspace.settings_search.input.as_ref()?;
        let menu_input = input.clone();
        let return_focus = return_focus.clone();
        Some(
            div()
                .w_full()
                .capture_key_down(move |event, w, cx| {
                    if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
                        return;
                    }
                    let composing =
                        menu_input.update(cx, |input, cx| input.marked_text_range(w, cx).is_some());
                    if composing {
                        return;
                    }
                    if menu_input.read(cx).value().is_empty() {
                        return_focus.focus(w, cx);
                    } else {
                        menu_input.update(cx, |input, cx| input.set_value("", w, cx));
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                })
                .child(
                    Input::new(input)
                        .focus_ring(false)
                        .small()
                        .h(px(32.))
                        .rounded(crate::ui::tokens::RADIUS_LG)
                        .cleanable(true)
                        .aria_label("搜索设置")
                        .prefix(app_icon("icons/hugeicons/search.svg").size(px(14.)))
                        .when(input.read(cx).value().is_empty(), |field| {
                            field.suffix(subtle(
                                if cfg!(target_os = "macos") {
                                    "⌘F"
                                } else {
                                    "Ctrl+F"
                                },
                                cx,
                            ))
                        }),
                ),
        )
    }

    pub(super) fn choose_settings_section(
        &mut self,
        section: SettingsSection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.settings = section;
        let state = &mut self.workspace.settings_search;
        if let Some(input) = &state.input
            && !input.read(cx).value().is_empty()
        {
            input.update(cx, |input, cx| input.set_value("", w, cx));
        }
        state.scroll.set_offset(Point::default());
        state.clear_target();
        cx.notify();
    }

    fn jump_to_setting(
        &mut self,
        section: SettingsSection,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_settings_section(section, w, cx);
        self.workspace.settings_search.target = Some(target);
        self.workspace.settings_search.pending_scroll = true;
        self.workspace.settings_search.flash = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = owner.update(cx, |app, cx| {
                app.workspace.settings_search.target = None;
                app.workspace.settings_search.pending_scroll = false;
                cx.notify();
            });
        }));
        self.focus_settings_section(w, cx);
    }

    pub(super) fn setting_anchor(&self, target: Target, row: Div, cx: &Context<Self>) -> Div {
        let state = &self.workspace.settings_search;
        if state.target != Some(target) {
            return row;
        }
        let scroll = state.scroll.clone();
        let owner = cx.weak_entity();
        div()
            .bg(cx.theme().selection)
            .child(row)
            .when(state.pending_scroll, |row| {
                row.on_children_prepainted(move |bounds, w, cx| {
                    let Some(row) = bounds.first() else { return };
                    let view = scroll.bounds();
                    let offset = scroll.offset() + point(px(0.), view.center().y - row.center().y);
                    let scroll = scroll.clone();
                    let owner = owner.clone();
                    w.defer(cx, move |_, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            let state = &mut app.workspace.settings_search;
                            if state.target == Some(target) && state.pending_scroll {
                                scroll.set_offset(offset);
                                state.pending_scroll = false;
                                cx.notify();
                            }
                        });
                    });
                })
            })
    }

    pub(super) fn settings_results<'a>(&self, value: &'a str) -> Option<Results<'a>> {
        let query = Query::new(value);
        if query.text.is_empty() {
            return None;
        }
        let groups = SettingsSection::ALL
            .into_iter()
            .filter_map(|section| {
                let mut rows = self.settings_entries(section);
                rows.retain(|row| {
                    query.matches(&[&row.title, &row.detail, &row.keywords, section.label()])
                });
                (!rows.is_empty()).then_some((section, rows))
            })
            .collect();
        Some(Results { query, groups })
    }

    fn settings_entries(&self, section: SettingsSection) -> Vec<Entry> {
        use Setting::*;
        match section {
            SettingsSection::General => [Send].map(Entry::builtin).into(),
            SettingsSection::Appearance => {
                [Theme, TextSize, WelcomeFont].map(Entry::builtin).into()
            }
            SettingsSection::Models => self
                .controller
                .registry
                .list()
                .iter()
                .map(|h| {
                    Entry::new(
                        Target::Harness(h.id()),
                        h.display_name(),
                        self.model_catalog_description(h.id()),
                        format!("代理 harness agent models {}", h.id().key()),
                    )
                })
                .collect(),
            SettingsSection::Data => {
                let mut database = Entry::builtin(Database);
                database.detail = data_path().display().to_string();
                vec![database, Entry::builtin(ArchiveLink)]
            }
            SettingsSection::Archived => {
                let projects = &self.controller.snapshot.projects;
                let names: HashMap<_, _> = projects.iter().map(|p| (p.id, p)).collect();
                self.archived_chats()
                    .into_iter()
                    .map(|chat| {
                        Entry::new(
                            Target::ArchivedChat(chat.id),
                            chat.title.clone(),
                            archive::archive_project_name(names.get(&chat.project_id).copied()),
                            format!("归档 恢复 archive restore {}", chat.harness.key()),
                        )
                    })
                    .chain(projects.iter().filter(|p| p.archived).map(|project| {
                        Entry::new(
                            Target::ArchivedProject(project.id),
                            project.name.clone(),
                            project.path.display().to_string(),
                            "归档 项目 恢复 archive project restore",
                        )
                    }))
                    .collect()
            }
            SettingsSection::Shortcuts => {
                let keys = self.controller.send_key();
                let mut entries = vec![Entry::builtin(AllShortcuts)];
                entries.extend(
                    [
                        (SendOrQueue, keys.send_shortcut()),
                        (Steer, keys.steer_shortcut()),
                        (Newline, keys.newline_shortcut()),
                    ]
                    .map(|(setting, key)| {
                        let mut entry = Entry::builtin(setting);
                        entry.detail = key.to_owned();
                        entry
                    }),
                );
                entries
            }
        }
    }

    pub(super) fn settings_result_page(&self, results: Results<'_>, cx: &Context<Self>) -> Div {
        let query = &results.query;
        let count: usize = results.groups.iter().map(|(_, rows)| rows.len()).sum();
        let mut page = div().child(settings_title("搜索结果"));
        if count == 0 {
            return page.child(
                div()
                    .mt(px(40.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_4()
                    .child(
                        app_icon("icons/hugeicons/search.svg")
                            .size(px(18.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("没有与“{}”相符的设置", query.text)),
                    )
                    .child(subtle("试试其他关键词，例如“主题”“代理”或“归档”。", cx)),
            );
        }
        page = page.child(super::workspace::subtitle(
            format!("“{}”匹配 {count} 项设置。按 Esc 清除搜索。", query.text),
            cx,
        ));
        for (section, rows) in results.groups {
            let mut card = settings_card(cx);
            let count = rows.len();
            for (index, row) in rows.into_iter().enumerate() {
                let target = row.target;
                let id = SharedString::from(format!("setting-result-{target:?}"));
                let label = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(marked(&row.title, query, cx)),
                    )
                    .when(!row.detail.is_empty(), |label| {
                        let (excerpted, detail) = query.excerpt(&row.detail);
                        let detail = if excerpted {
                            format!("…{detail}")
                        } else {
                            detail.to_owned()
                        };
                        label.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(cx.theme().muted_foreground)
                                .child(marked(&detail, query, cx)),
                        )
                    });
                card = card.child(
                    div()
                        .when(index > 0, |row| {
                            row.border_t_1().border_color(cx.theme().border)
                        })
                        .child(
                            Button::new(id)
                                .focus_ring(false)
                                .ghost()
                                .w_full()
                                .h_auto()
                                .min_h(px(48.))
                                .rounded_none()
                                .px(px(14.))
                                .py(px(8.))
                                .accessibility_label(row.title)
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .gap_2()
                                        .items_center()
                                        .child(label)
                                        .child(
                                            app_icon("icons/hugeicons/arrow-right.svg")
                                                .size(px(14.))
                                                .flex_shrink_0()
                                                .text_color(cx.theme().muted_foreground),
                                        ),
                                )
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    app.jump_to_setting(section, target, w, cx)
                                })),
                        ),
                );
            }
            page = page.child(
                div()
                    .mt(px(28.))
                    .child(settings_group_title(section.label(), count, cx))
                    .child(card),
            );
        }
        page
    }
}

fn marked(text: &str, query: &Query<'_>, cx: &gpui_kit::App) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(cx.theme().warning.opacity(0.24)),
        ..Default::default()
    };
    StyledText::new(text.to_owned())
        .with_highlights(query.ranges(text).into_iter().map(|r| (r, style)))
}
