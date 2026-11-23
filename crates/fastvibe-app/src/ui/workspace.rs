use super::*;
use fastvibe_core::repository::{ArtifactFile, UsageSample};
use gpui_kit::component::FocusableExt;

use gpui_kit::component::Selectable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkspacePage {
    Overview,
    Artifacts,
    Routines,
    Marketplace,
    Usage,
}
impl WorkspacePage {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Overview => "总览",
            Self::Artifacts => "作品",
            Self::Routines => "例行任务",
            Self::Marketplace => "市场",
            Self::Usage => "用量",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Chat(Option<Uuid>, Option<Uuid>),
    Page(WorkspacePage),
}

enum PageData {
    Usage(Vec<UsageSample>),
    Artifacts(Vec<ArtifactFile>),
    Routines(Vec<fastvibe_core::repository::Routine>),
}

#[derive(Default)]
pub(super) struct WorkspaceState {
    pub(super) marketplace: super::marketplace::MarketplaceState,
    pub(super) usage: Vec<UsageSample>,
    pub(super) artifacts: Vec<ArtifactFile>,
    pub(super) routines: Vec<fastvibe_core::repository::Routine>,
    pub(super) serif_welcome: bool,
    pub(super) settings: super::settings::SettingsSection,
    pub(super) settings_modal: Option<WeakEntity<super::settings::SettingsModal>>,
    pub(super) settings_search: super::settings::SearchState,
    pub(super) archive_error: Option<(Uuid, String)>,
    pub(super) error: Option<String>,
    pub(super) load: Option<Task<()>>,
    pub(super) loaded_page: Option<WorkspacePage>,
    pub(super) only_project: Option<Uuid>,
    pub(super) overview: super::overview::OverviewPreferences,
    pub(super) overview_data: super::overview::OverviewData,
    pub(super) status_filter: Option<super::overview::OverviewStatus>,
    pub(super) inbox_selection: Option<Uuid>,
    pub(super) inbox_expanded: HashSet<super::overview::OverviewStatus>,
    pub(super) usage_day: Option<chrono::NaiveDate>,
    pub(super) period: Option<i64>,
    pub(super) artifact_type: Option<&'static str>,
}

impl App {
    pub(super) fn open_page(
        &mut self,
        page: WorkspacePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opening a workspace page hides every conversation, including split panes.
        self.attachment_imports.borrow_mut().cancel_deferred_sends();
        self.close_sidebar_drawer(false, window, cx);
        self.reset_navigator(window, cx);
        if page == WorkspacePage::Overview && self.page != Some(page) {
            self.workspace.status_filter = None;
            self.workspace.inbox_expanded.clear();
            self.workspace.inbox_selection = None;
        }
        self.page = Some(page);
        self.sync_shown_chats(window, cx);
        if page == WorkspacePage::Marketplace {
            self.refresh_marketplace(window, cx);
        }
        self.renaming = None;
        self.remember_destination(Destination::Page(page));
        window.blur(cx);
        self.refresh_page_data(cx);
        cx.notify();
    }

    pub(super) fn refresh_page_data(&mut self, cx: &mut Context<Self>) {
        self.workspace.load = None;
        self.workspace.error = None;
        let Some(
            page @ (WorkspacePage::Usage | WorkspacePage::Artifacts | WorkspacePage::Routines),
        ) = self.page
        else {
            return;
        };
        let path = data_path();
        let task = cx.background_executor().spawn(async move {
            let repo = Repository::open_reader(path)?;
            match page {
                WorkspacePage::Usage => repo.workspace_usage().map(PageData::Usage),
                WorkspacePage::Artifacts => repo.artifact_files().map(PageData::Artifacts),
                WorkspacePage::Routines => repo.routines().map(PageData::Routines),
                _ => unreachable!(),
            }
        });
        self.workspace.load = Some(cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.page != Some(page) {
                    return;
                }
                match result {
                    Ok(PageData::Usage(data)) => this.workspace.usage = data,
                    Ok(PageData::Artifacts(data)) => this.workspace.artifacts = data,
                    Ok(PageData::Routines(data)) => this.workspace.routines = data,
                    Err(e) => this.workspace.error = Some(e.to_string()),
                }
                this.workspace.loaded_page = Some(page);
                this.workspace.load = None;
                cx.notify()
            });
        }));
    }

    pub(super) fn remember_destination(&mut self, target: Destination) {
        if !self.navigating && self.navigation.get(self.navigation_index) != Some(&target) {
            self.navigation.truncate(self.navigation_index + 1);
            self.navigation.push(target);
            self.navigation_index = self.navigation.len() - 1;
        }
    }

    pub(super) fn workspace_page(
        &self,
        page: WorkspacePage,
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let narrow = width < px(620.);
        let body = if let Some(e) = &self.workspace.error {
            div().child(e.clone()).child(
                Button::new("page-retry")
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .label("重试")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_page_data(cx);
                        cx.notify()
                    })),
            )
        } else if self.workspace.load.is_some() && self.workspace.loaded_page != Some(page) {
            div().mt_4().child(Spinner::new().small())
        } else {
            match page {
                WorkspacePage::Overview => self.overview_page(width, cx),
                WorkspacePage::Usage => self.usage_page(width, cx),
                WorkspacePage::Artifacts => self.artifacts_page(width, cx),
                WorkspacePage::Routines => self.routines_page(cx),
                WorkspacePage::Marketplace => self.marketplace_page(width, cx),
            }
        };
        if page == WorkspacePage::Usage {
            let collapsed = self.sidebar_has_corner();
            let inset = if collapsed && cfg!(target_os = "macos") {
                corner_tools_x()
            } else {
                px(20.)
            };
            let mut header = TitleBar::new()
                .h(MAIN_HEADER_HEIGHT)
                .pl(inset)
                .border_b_0()
                .bg(cx.theme().background);
            if collapsed {
                header = header.child(self.collapsed_corner(cx));
            }
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(page.title()))
                    .child(subtle("本机", cx)),
            );
            return div()
                .flex()
                .flex_col()
                .size_full()
                .bg(cx.theme().background)
                .child(header)
                .child(
                    div()
                        .id("usage-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(div().px(px(16.)).pt(px(4.)).pb(px(24.)).child(body)),
                );
        }
        let title = div()
            .text_size(px(if narrow { 20. } else { 24. }))
            .line_height(px(if narrow { 26. } else { 32. }))
            .font_weight(FontWeight::MEDIUM)
            .child(page.title());
        let max_width = match page {
            WorkspacePage::Overview => 1280.,
            WorkspacePage::Usage => 1180.,
            WorkspacePage::Artifacts => 1120.,
            WorkspacePage::Marketplace => 1021.,
            _ => 960.,
        };
        let pane = div()
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .child(
                div()
                    .id(("workspace-page", page as usize))
                    .size_full()
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(max_width))
                            .pt(px(if self.sidebar_has_corner() {
                                60.
                            } else if narrow {
                                52.
                            } else if page == WorkspacePage::Marketplace {
                                40.
                            } else {
                                46.
                            }))
                            .px(px(if narrow {
                                16.
                            } else if width < px(880.) {
                                24.
                            } else {
                                32.
                            }))
                            .pb(px(if page == WorkspacePage::Marketplace {
                                if narrow { 48. } else { 64. }
                            } else if narrow {
                                40.
                            } else {
                                56.
                            }))
                            .when(
                                page != WorkspacePage::Overview || self.workspace.error.is_some(),
                                |el| el.child(title),
                            )
                            .child(body),
                    ),
            );
        let mut drag = TitleBar::new()
            .h(px(40.))
            .w_full()
            .border_b_0()
            .bg(gpui_kit::transparent_black());
        if self.sidebar_has_corner() {
            let inset = if cfg!(target_os = "macos") {
                corner_tools_x()
            } else {
                px(12.)
            };
            drag = drag
                .h(MAIN_HEADER_HEIGHT)
                .pl(inset)
                .child(self.collapsed_corner(cx));
        }
        pane.child(div().absolute().top_0().left_0().right_0().child(drag))
    }

    pub(super) fn open_artifact_file(
        &mut self,
        path: &Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_file() {
            cx.open_with_system(path);
        } else {
            self.report("文件已移动或删除", w, cx);
        }
    }

    pub(super) fn project_filter(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = self
            .workspace
            .only_project
            .and_then(|id| {
                self.controller
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| p.id == id)
            })
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "所有项目".into());
        let projects = self.controller.snapshot.projects.clone();
        let weak = cx.weak_entity();
        Button::new("workspace-project-filter")
            .focus_ring(false)
            .ghost()
            .small()
            .label(label)
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in std::iter::once((None, "所有项目".to_owned())).chain(
                    projects
                        .iter()
                        .filter(|p| !p.archived)
                        .map(|p| (Some(p.id), p.name.clone())),
                ) {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.workspace.only_project = id;
                            this.workspace.usage_day = None;
                            cx.notify()
                        });
                    }));
                }
                menu
            })
    }

    fn artifacts_page(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .mt_4()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(self.project_filter(cx));
        for (i, kind) in [None, Some("文档"), Some("网页"), Some("媒体")]
            .into_iter()
            .enumerate()
        {
            tabs = tabs.child(
                Button::new(("artifact-filter", i))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .selected(self.workspace.artifact_type == kind)
                    .label(kind.unwrap_or("全部"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.artifact_type = kind;
                        cx.notify()
                    })),
            );
        }
        let files: Vec<_> = self
            .workspace
            .artifacts
            .iter()
            .filter(|f| {
                self.workspace
                    .only_project
                    .is_none_or(|p| p == f.project_id)
                    && self
                        .workspace
                        .artifact_type
                        .is_none_or(|k| k == artifact_kind(&f.path))
            })
            .collect();
        let mut body = div()
            .child(subtitle("浏览会话生成的文档、网页和媒体。", cx))
            .child(tabs);
        if files.is_empty() {
            return body.child(empty("暂无作品", "会话生成的文件会出现在这里。", cx));
        }
        let gutter = if width < px(620.) {
            16.
        } else if width < px(880.) {
            24.
        } else {
            32.
        };
        let available = logical_width(width).min(1120.) - 2. * gutter;
        let columns = ((available + 14.) / 234.).floor().max(1.);
        let card_width = ((available - (columns - 1.) * 14.) / columns).max(1.);
        let mut groups = std::collections::BTreeMap::new();
        for file in files {
            let Some(session) = self
                .controller
                .snapshot
                .sessions
                .iter()
                .find(|s| s.id == file.session_id)
            else {
                continue;
            };
            let project = self
                .controller
                .snapshot
                .projects
                .iter()
                .find(|p| p.id == file.project_id)
                .map(|p| p.name.as_str())
                .unwrap_or("");
            groups
                .entry((project, session.title.as_str(), session.id))
                .or_insert_with(Vec::new)
                .push(file);
        }
        for ((project, session_title, id), group) in groups {
            let mut grid = div().mt_2().flex().flex_wrap().gap(px(14.));
            for file in group {
                let path = file.path.clone();
                let key = format!("artifact-{id}-{}", path.display());
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let extension = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_uppercase();
                let glyph = match artifact_kind(&path) {
                    "媒体" => "icons/hugeicons/image.svg",
                    "网页" => "icons/hugeicons/laptop.svg",
                    _ => "icons/hugeicons/file-code.svg",
                };
                let show_in_folder = path.clone();
                grid = grid.child(
                    div()
                        .w(px(card_width))
                        .min_w_0()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .overflow_hidden()
                        .child(
                            Button::new(SharedString::from(key.clone()))
                                .focus_ring(false)
                                .ghost()
                                .w_full()
                                .h(px(94.))
                                .bg(cx.theme().secondary)
                                .accessibility_label(format!("打开 {name}"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(app_icon(glyph).size(px(24.)))
                                        .child(subtle(extension, cx)),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.open_artifact_file(&path, w, cx);
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .px_2()
                                .py_1()
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .child(
                                    Button::new(SharedString::from(format!("{key}-reveal")))
                                        .focus_ring(false)
                                        .ghost()
                                        .small()
                                        .accessibility_label("在文件管理器中显示")
                                        .tooltip("在文件管理器中显示")
                                        .icon(
                                            app_icon("icons/hugeicons/folder-open.svg")
                                                .size(crate::ui::tokens::ICON_MD),
                                        )
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            if show_in_folder.exists() {
                                                cx.reveal_path(&show_in_folder)
                                            } else {
                                                this.report("文件已移动或删除", w, cx)
                                            }
                                        })),
                                ),
                        ),
                );
            }
            body = body.child(
                div()
                    .mt(px(28.))
                    .child(subtle(project, cx))
                    .child(
                        Button::new(SharedString::from(format!("artifacts-session-{id}")))
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .label(session_title.to_owned())
                            .tooltip("打开来源会话")
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.select_session(id, w, cx)),
                            ),
                    )
                    .child(grid),
            );
        }
        body
    }
}

pub(super) fn subtitle(text: impl Into<String>, cx: &gpui_kit::App) -> Div {
    div()
        .mt_1()
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
pub(super) fn subtle(text: impl Into<String>, cx: &gpui_kit::App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
pub(super) fn section_title(text: &'static str, cx: &gpui_kit::App) -> Div {
    div()
        .mb_2()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().foreground)
        .child(text)
}
pub(super) fn empty(title: &'static str, hint: &'static str, cx: &gpui_kit::App) -> Div {
    div()
        .w_full()
        .py(px(52.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(subtle(hint, cx))
}
fn artifact_kind(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "网页",
        "png" | "svg" | "webp" | "gif" | "jpeg" | "jpg" | "mp4" | "mov" | "wav" | "mp3" => "媒体",
        _ => "文档",
    }
}
pub(super) fn run_state_text(state: fastvibe_core::harness::RunState) -> &'static str {
    use fastvibe_core::harness::RunState::*;
    match state {
        Starting | Running => "运行中",
        Waiting => "等待处理",
        Completed => "已完成",
        Failed => "失败",
        Stopped => "已停止",
        Interrupted => "已中断",
    }
}
pub(super) fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
