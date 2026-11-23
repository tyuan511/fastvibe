use super::*;
use fastvibe_app::presentation::{active_plan_summary, reviewed_files};
use gpui_kit::component::progress::ProgressCircle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InspectorTab {
    Files,
    Changes,
    Details,
    Activity,
}

impl App {
    /// Right-hand workbench drawer: shows session file diffs and plan/usage
    /// details backed directly by `SessionView`.
    pub(super) fn inspector_drawer(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let view = self.controller.view.as_ref();
        let plan = view
            .filter(|_| self.inspector_tab == InspectorTab::Details)
            .and_then(active_plan_summary);
        let active = self.controller.active();
        let context_pct = (self.inspector_tab == InspectorTab::Details)
            .then(|| self.controller.tray_context().usage.percent())
            .flatten();
        let project = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == self.controller.snapshot.active_project);
        let branch = self.current_worktree().map(|git| git.head.clone());
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let tab_button =
            |id: &'static str, label: String, tab: InspectorTab, cx: &Context<Self>| {
                let active_tab = self.inspector_tab == tab;
                let hover_bg = sidebar_hover(cx.theme().sidebar_accent);
                div()
                    .id(id)
                    .key_context(WORKSPACE_CONTROLS)
                    .tab_index(0)
                    .focus_visible(|s| s.bg(hover_bg))
                    .h(px(26.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(crate::ui::tokens::RADIUS_MD)
                    .cursor_pointer()
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .font_weight(if active_tab {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(active_tab, |el| {
                        el.bg(cx.theme().secondary)
                            .text_color(cx.theme().foreground)
                    })
                    .when(!active_tab, |el| {
                        el.text_color(muted).hover(move |s| s.bg(hover_bg))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.inspector_tab = tab;
                        cx.notify();
                    }))
            };

        let header = div()
            .h(MAIN_HEADER_HEIGHT)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(tab_button(
                        "inspector-tab-files",
                        "文件".into(),
                        InspectorTab::Files,
                        cx,
                    ))
                    .child(tab_button(
                        "inspector-tab-changes",
                        "变更".into(),
                        InspectorTab::Changes,
                        cx,
                    ))
                    .child(tab_button(
                        "inspector-tab-details",
                        "详情".into(),
                        InspectorTab::Details,
                        cx,
                    ))
                    .child(tab_button(
                        "inspector-tab-events",
                        "活动".into(),
                        InspectorTab::Activity,
                        cx,
                    )),
            )
            .child(
                icon_button(
                    "close-inspector",
                    "icons/hugeicons/close.svg",
                    px(15.),
                    px(26.),
                    "关闭工作台面板",
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector_open = false;
                    cx.notify();
                })),
            );

        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(10.))
            .py(px(10.));

        match self.inspector_tab {
            InspectorTab::Activity => content = content.child(self.event_history_panel(cx)),
            InspectorTab::Files => content = content.h_full().child(self.files_pane(width, cx)),
            InspectorTab::Changes => {
                let files: Vec<_> = view
                    .into_iter()
                    .flat_map(|session| &session.runs)
                    .flat_map(|run| reviewed_files(&run.view))
                    .collect();
                content = content.h_full().child(self.git_pane(width, &files, cx));
            }
            InspectorTab::Details => {
                if let Some(session) = active {
                    let harness_name = self
                        .controller
                        .registry
                        .get(session.harness)
                        .map(|h| h.display_name())
                        .unwrap_or_else(|| session.harness.label().into());
                    let mut meta_card = div()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("会话环境"),
                        )
                        .child(meta_row("代理", harness_name, false, cx))
                        .child(meta_row("模型", session.model.clone(), true, cx))
                        .child(meta_row(
                            "工作目录",
                            session.working_directory.display().to_string(),
                            true,
                            cx,
                        ));
                    if let Some(p) = project {
                        meta_card = meta_card.child(meta_row("项目", p.name.clone(), false, cx));
                    }
                    if let Some(branch) = branch {
                        meta_card = meta_card.child(meta_row("分支", branch, true, cx));
                    }
                    if let Some(pct) = context_pct {
                        let ring_color = if pct >= 80 {
                            cx.theme().warning
                        } else {
                            cx.theme().info
                        };
                        meta_card = meta_card.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .child(div().text_color(muted).child("上下文占用"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .font_family(mono.clone())
                                        .child(
                                            ProgressCircle::new("inspector-ctx-ring")
                                                .xsmall()
                                                .value(pct as f32)
                                                .color(ring_color),
                                        )
                                        .child(format!("{pct}%")),
                                ),
                        );
                    }
                    content = content.child(meta_card);
                }

                if let Some(summary) = plan {
                    content = content.child(
                        div()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().popover)
                            .child(header::plan::checklist(summary.plan, summary.own_turn, cx)),
                    );
                }

                if let Some(view) = view {
                    let latest_usage = view
                        .runs
                        .iter()
                        .rev()
                        .flat_map(|r| {
                            r.view
                                .usage
                                .iter()
                                .rev()
                                .filter(move |u| u.value.is_model_usage(r.harness.key()))
                        })
                        .next();
                    if let Some(u) = latest_usage {
                        let t = &u.value.tokens;
                        let mut usage_card = div()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().popover)
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("最近用量"),
                            );
                        for (label, val) in [
                            ("输入 Token", t.input),
                            ("输出 Token", t.output),
                            ("缓存读取", t.cache_read),
                            ("合计", t.total),
                        ] {
                            if let Some(v) = val {
                                usage_card =
                                    usage_card.child(meta_row(label, v.to_string(), true, cx));
                            }
                        }
                        if let Some(cost) = u.value.cost_usd {
                            usage_card =
                                usage_card.child(meta_row("费用", format!("${cost:.4}"), true, cx));
                        }
                        content = content.child(usage_card);
                    }
                }
            }
        }

        div()
            .w(width)
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(header)
            .child({
                let area = div().flex_1().min_h_0();
                if matches!(
                    self.inspector_tab,
                    InspectorTab::Activity | InspectorTab::Details
                ) {
                    area.overflow_y_scrollbar()
                        .child(content)
                        .into_any_element()
                } else {
                    area.child(content).into_any_element()
                }
            })
    }

    /// Cycles or sets the app theme mode.
    pub(super) fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = self.controller.repo.set_preference_value("theme", &pref) {
            self.report(e, window, cx);
            return;
        }
        self.theme_preference = pref;
        pref.apply(window, cx);
        cx.notify();
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub(super) fn apply(self, window: &mut Window, cx: &mut Context<App>) {
        use gpui_kit::component::{Theme, ThemeMode};
        match self {
            Self::System => Theme::sync_system_appearance(Some(window), cx),
            Self::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Self::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        }
    }
    pub(super) fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub(super) fn icon_and_tooltip(self) -> (&'static str, &'static str) {
        match self {
            Self::System => ("icons/monitor.svg", "主题：跟随系统（点击切换）"),
            Self::Light => ("icons/sun.svg", "主题：浅色（点击切换）"),
            Self::Dark => ("icons/moon.svg", "主题：深色（点击切换）"),
        }
    }
}

fn meta_row(label: &str, value: String, mono: bool, cx: &Context<App>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .text_size(crate::ui::tokens::TEXT_CAPTION)
        .child(
            div()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(mono, |el| {
                    el.font_family(cx.theme().mono_font_family.clone())
                })
                .child(value),
        )
}
