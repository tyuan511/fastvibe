//! File previews and Git changes for the session's working directory.
use gpui_kit::component::FocusableExt;
mod addressed;
mod git_actions;
mod review;
use super::*;
use fastvibe_app::presentation::ReviewedFile;
use fastvibe_core::worktree::browser::{self, Change, Changes, Entry, Preview, Source};
use gpui_kit::component::Selectable;

const BATCH: usize = 150;
const DEFAULT_TREE_RATIO: f32 = 0.30;
type Loaded<T> = Result<T, String>;

#[derive(Clone, Copy)]
struct ResizeWorkbench;
impl Render for ResizeWorkbench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone, Debug)]
enum Document {
    File(PathBuf),
    Mention {
        root: PathBuf,
        path: PathBuf,
        lines: Option<(usize, usize)>,
    },
    Diff(Change),
    GitFile(Change),
    Reported(ReviewedFile, Option<PathBuf>),
}
impl Document {
    fn path(&self) -> &Path {
        match self {
            Self::File(path) | Self::Mention { path, .. } => path,
            Self::Reported(file, _) => Path::new(&file.path),
            Self::Diff(change) | Self::GitFile(change) => &change.path,
        }
    }
}

#[derive(Default)]
pub(super) struct Workbench {
    cwd: Option<PathBuf>,
    branch: Option<String>,
    last_finished: Option<Uuid>,
    generation: u64,
    loading: HashSet<PathBuf>,
    directories: HashMap<PathBuf, Loaded<Vec<Entry>>>,
    expanded: HashSet<PathBuf>,
    limits: HashMap<PathBuf, usize>,
    git_limit: usize,
    git_loading: bool,
    git: Option<Loaded<Option<Changes>>>,
    document: Option<Document>,
    preview: Option<Loaded<Preview>>,
    preview_revision: u64,
    addressed: Option<Entity<addressed::Code>>,
    review: Option<review::Review>,
    folded_groups: HashSet<Source>,
    filter: Option<Entity<InputState>>,
    filter_subscription: Option<Subscription>,
    inspector_tree_hidden: bool,
    tree_ratio: Option<f32>,
}

impl App {
    pub(super) fn sync_workbench(&mut self, cx: &mut Context<Self>) {
        let cwd = if self.page.is_none() && self.inspector_open {
            self.controller
                .active()
                .map(|s| s.working_directory.clone())
        } else {
            None
        };
        let branch = self.current_worktree().map(|g| g.head.clone());
        let last_finished = self.controller.view.as_ref().and_then(|v| {
            v.runs
                .iter()
                .rev()
                .find(|r| r.view.state.is_some_and(|s| s.is_terminal()))
                .map(|r| r.run_id)
        });
        if self.bench.cwd != cwd || self.bench.branch != branch {
            self.bench = Workbench {
                tree_ratio: self.bench.tree_ratio.or_else(|| {
                    self.controller
                        .repo
                        .preference_value::<f32>("workbench.tree_ratio")
                        .ok()
                        .flatten()
                        .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
                }),
                cwd,
                branch,
                last_finished,
                generation: self.bench.generation.wrapping_add(1),
                git_limit: BATCH,
                ..Default::default()
            };
        } else if self.bench.last_finished != last_finished {
            self.bench.last_finished = last_finished;
            self.refresh_workbench(cx);
        }
        if self.bench.cwd.is_none() {
            return;
        }
        match self.inspector_tab {
            InspectorTab::Files => self.load_directory(PathBuf::new(), cx),
            InspectorTab::Changes if !self.bench.git_loading && self.bench.git.is_none() => {
                self.load_git(cx)
            }
            _ => {}
        }
    }

    fn load_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(cwd) = self.bench.cwd.clone() else {
            return;
        };
        if self.bench.directories.contains_key(&path) || !self.bench.loading.insert(path.clone()) {
            return;
        }
        let generation = self.bench.generation;
        let dir = path.clone();
        let pending = cx
            .background_executor()
            .spawn(async move { browser::entries(&cwd, &dir).map_err(|e| format!("{e:#}")) });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.generation == generation {
                    this.bench.loading.remove(&path);
                    this.bench.directories.insert(path, result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_git(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.bench.cwd.clone() else {
            return;
        };
        self.bench.git_loading = true;
        let generation = self.bench.generation;
        let pending = cx
            .background_executor()
            .spawn(async move { browser::changes(&cwd).map_err(|e| format!("{e:#}")) });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.generation == generation {
                    let status_read = result.is_ok();
                    this.bench.git = Some(result);
                    this.bench.git_loading = false;
                    if status_read
                        && let Some(doc) = this.bench.document.clone()
                        && let Document::Diff(change) | Document::GitFile(change) = &doc
                    {
                        let replacement = this
                            .bench
                            .git
                            .as_ref()
                            .and_then(|g| g.as_ref().ok()?.as_ref())
                            .and_then(|g| {
                                g.files
                                    .iter()
                                    .find(|f| f.path == change.path && f.source == change.source)
                                    .or_else(|| g.files.iter().find(|f| f.path == change.path))
                            })
                            .cloned();
                        if let Some(file) = replacement {
                            this.open_document(
                                if matches!(doc, Document::GitFile(_)) {
                                    Document::GitFile(file)
                                } else {
                                    Document::Diff(file)
                                },
                                cx,
                            );
                        } else {
                            this.bench.document = None;
                            this.bench.preview = None;
                            this.bench.review = None;
                        }
                    }
                    if let Some(Document::Reported(_, Some(path))) = &this.bench.document
                        && let Some(git) = this
                            .bench
                            .git
                            .as_ref()
                            .and_then(|g| g.as_ref().ok()?.as_ref())
                        && let Some(live) = git
                            .files
                            .iter()
                            .filter(|c| &c.path == path)
                            .min_by_key(|c| c.source == Source::Index)
                            .cloned()
                    {
                        this.open_document(Document::Diff(live), cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn show_mentioned_file(
        &mut self,
        root: &Path,
        path: &Path,
        lines: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Files;
        self.sync_workbench(cx);
        if self.bench.cwd.as_deref() == Some(root) {
            for parent in path
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty())
            {
                self.bench.expanded.insert(parent.into());
                self.load_directory(parent.into(), cx);
            }
        }
        self.open_document(
            Document::Mention {
                root: root.into(),
                path: path.into(),
                lines,
            },
            cx,
        );
    }

    pub(super) fn review_file(&mut self, file: ReviewedFile, cx: &mut Context<Self>) {
        self.review_turn_file(file, None, cx);
    }

    pub(super) fn review_turn_file(
        &mut self,
        file: ReviewedFile,
        tracked: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Changes;
        self.sync_workbench(cx);
        let live = tracked.is_some();
        self.open_document(Document::Reported(file, tracked), cx);
        if live && !self.bench.git_loading {
            self.refresh_workbench(cx);
        }
    }

    pub(super) fn show_git_changes(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Changes;
        self.sync_workbench(cx);
        self.bench.document = change.map(Document::Diff);
        self.bench.preview_revision = self.bench.preview_revision.wrapping_add(1);
        self.bench.preview = None;
        self.bench.review = None;
        if self.bench.git_loading {
            cx.notify();
        } else {
            self.refresh_workbench(cx);
        }
    }

    fn open_document(&mut self, doc: Document, cx: &mut Context<Self>) {
        self.bench.review = None;
        self.bench.addressed = None;
        let root = match &doc {
            Document::Reported(..) => {
                self.bench.preview_revision = self.bench.preview_revision.wrapping_add(1);
                self.bench.preview = None;
                self.bench.document = Some(doc);
                cx.notify();
                return;
            }
            Document::File(_) => self.bench.cwd.clone(),
            Document::Mention { root, .. } => Some(root.clone()),
            Document::Diff(_) | Document::GitFile(_) => self
                .bench
                .git
                .as_ref()
                .and_then(|r| r.as_ref().ok()?.as_ref())
                .map(|g| g.root.clone()),
        };
        let Some(root) = root else { return };
        self.bench.document = Some(doc.clone());
        self.bench.preview = None;
        self.bench.preview_revision = self.bench.preview_revision.wrapping_add(1);
        let revision = self.bench.preview_revision;
        let generation = self.bench.generation;
        let pending = cx.background_executor().spawn(async move {
            match &doc {
                Document::Reported(..) => {
                    unreachable!("reported diffs come from the stored session")
                }
                Document::File(path) | Document::Mention { path, .. } => browser::file(&root, path),
                Document::Diff(change) => browser::patch(&root, change),
                Document::GitFile(change) => browser::changed_file(&root, change),
            }
            .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.generation == generation && this.bench.preview_revision == revision {
                    if matches!(this.bench.document, Some(Document::Diff(_)))
                        && let Ok(Preview::Text { value, .. }) = &result
                    {
                        this.bench.review = review::Review::from_patch(value);
                    }
                    if let Some(Document::Mention {
                        lines: Some(lines), ..
                    }) = &this.bench.document
                        && let Ok(Preview::Text { value, .. }) = &result
                        && !value.is_empty()
                    {
                        this.bench.addressed =
                            Some(cx.new(|cx| addressed::Code::new(value, *lines, cx)));
                    }
                    this.bench.preview = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn refresh_workbench(&mut self, cx: &mut Context<Self>) {
        self.bench.generation = self.bench.generation.wrapping_add(1);
        self.bench.directories.clear();
        self.bench.loading.clear();
        self.bench.git = None;
        self.bench.git_loading = false;
        if self.inspector_tab == InspectorTab::Files {
            self.load_directory(PathBuf::new(), cx);
            for dir in self.bench.expanded.clone() {
                self.load_directory(dir, cx);
            }
            if let Some(doc @ (Document::File(_) | Document::Mention { .. })) =
                self.bench.document.clone()
            {
                self.open_document(doc, cx);
            }
        } else if self.inspector_tab == InspectorTab::Changes {
            self.load_git(cx);
        }
        cx.notify();
    }

    pub(super) fn files_pane(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let name = self
            .bench
            .cwd
            .as_deref()
            .map(browser::filename)
            .unwrap_or_default();
        let mut list = div().flex().flex_col();
        self.file_rows(Path::new(""), 0, &mut list, cx);
        let browser = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.browser_header(name, cx))
            .child(list);
        self.browser_with_preview(
            browser,
            width,
            matches!(
                self.bench.document,
                Some(Document::File(_) | Document::Mention { .. })
            ),
            cx,
        )
    }

    fn browser_with_preview(
        &self,
        browser: Div,
        width: Pixels,
        viewing: bool,
        cx: &Context<Self>,
    ) -> Div {
        let self_scrolling = self.bench.review.is_some()
            || (self.bench.addressed.is_some()
                && matches!(self.bench.document, Some(Document::Mention { .. })));
        let compact = width < px(360.) || (viewing && self.bench.inspector_tree_hidden);
        if compact {
            return div()
                .flex_1()
                .min_h_0()
                .child(if viewing && self_scrolling {
                    self.document_panel(width, cx).into_any_element()
                } else {
                    div()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(if viewing {
                            self.document_panel(width, cx)
                        } else {
                            browser
                        })
                        .into_any_element()
                });
        }
        let preview = if viewing {
            self.document_panel(width, cx)
        } else {
            div()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .border(px(0.5))
                .border_color(cx.theme().border)
                .child(status("选择文件后预览", cx))
        };
        let available = width - px(30.);
        let tree_width = (available * self.bench.tree_ratio.unwrap_or(DEFAULT_TREE_RATIO))
            .clamp(px(132.), (available - px(200.)).max(px(132.)));
        div()
            .flex()
            .h_full()
            .min_h_0()
            .gap(px(8.))
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<ResizeWorkbench>, _, cx| {
                    let x = (event.event.position.x - event.bounds.origin.x)
                        .clamp(px(132.), (available - px(200.)).max(px(132.)));
                    this.bench.tree_ratio = Some(f32::from(x) / f32::from(available));
                    cx.notify();
                },
            ))
            .on_drop(cx.listener(|this, _: &ResizeWorkbench, window, cx| {
                if let Some(ratio) = this.bench.tree_ratio
                    && let Err(error) = this
                        .controller
                        .repo
                        .set_preference_value("workbench.tree_ratio", &ratio)
                {
                    this.report(error, window, cx);
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .relative()
                    .w(tree_width)
                    .h_full()
                    .flex_shrink_0()
                    .child(div().size_full().overflow_y_scrollbar().child(browser))
                    .child(
                        resize_handle("review-tree-resize", Axis::Horizontal)
                            .inside(HandleEdge::Trailing)
                            .on_drag(ResizeWorkbench, |drag, _, _, cx| cx.new(|_| *drag)),
                    ),
            )
            .child({
                let frame = div().flex_1().h_full().min_w_0();
                if viewing && self_scrolling {
                    frame.child(preview).into_any_element()
                } else {
                    frame
                        .overflow_y_scrollbar()
                        .child(preview)
                        .into_any_element()
                }
            })
    }

    fn file_rows(&self, dir: &Path, depth: usize, list: &mut Div, cx: &Context<Self>) {
        let entries = match self.bench.directories.get(dir) {
            Some(Ok(entries)) => entries,
            Some(Err(e)) => {
                list.extend([status(e, cx).into_any_element()]);
                return;
            }
            None => {
                list.extend([status("正在读取文件…", cx).into_any_element()]);
                return;
            }
        };
        if entries.is_empty() {
            list.extend([status("空文件夹", cx).into_any_element()]);
            return;
        }
        let limit = self.bench.limits.get(dir).copied().unwrap_or(BATCH);
        for entry in entries.iter().take(limit) {
            let path = entry.path.clone();
            let directory = entry.directory;
            let open = self.bench.expanded.contains(&path);
            let selected = matches!(&self.bench.document, Some(Document::File(p)) if p == &path)
                || matches!(&self.bench.document,Some(Document::Mention{root,path:p,..}) if p==&path && Some(root)==self.bench.cwd.as_ref());
            let hover = cx.theme().secondary;
            let row = div()
                .id(SharedString::from(format!("tree-{path:?}")))
                .key_context(WORKSPACE_CONTROLS)
                .tab_index(0)
                .focus_visible(|s| s.bg(hover))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(selected, |s| s.bg(cx.theme().secondary))
                .w_full()
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(6.))
                .pr(px(6.))
                .pl(px(8. + (depth.min(12) * 14) as f32))
                .rounded(crate::ui::tokens::RADIUS_MD)
                .child(div().w(px(12.)).flex_shrink_0().when(directory, |v| {
                    v.child(
                        app_icon(if open {
                            "icons/hugeicons/arrow-down.svg"
                        } else {
                            "icons/hugeicons/arrow-right.svg"
                        })
                        .size(px(12.))
                        .text_color(cx.theme().muted_foreground),
                    )
                }))
                .child(
                    app_icon(if directory {
                        if open {
                            "icons/hugeicons/folder-open.svg"
                        } else {
                            "icons/hugeicons/folder.svg"
                        }
                    } else {
                        "icons/hugeicons/file-code.svg"
                    })
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .child(browser::filename(&path)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if directory {
                        if this.bench.expanded.insert(path.clone()) {
                            this.load_directory(path.clone(), cx);
                        } else {
                            this.bench.expanded.remove(&path);
                        }
                        cx.notify();
                    } else {
                        this.open_document(Document::File(path.clone()), cx);
                    }
                }));
            list.extend([row.into_any_element()]);
            if directory && open {
                self.file_rows(&entry.path, depth + 1, list, cx);
            }
        }
        if entries.len() > limit {
            let path = dir.to_owned();
            list.extend([
                Button::new(SharedString::from(format!("more-files-{}", dir.display())))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .label(format!("显示更多（剩余 {}）", entries.len() - limit))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *this.bench.limits.entry(path.clone()).or_insert(BATCH) += BATCH;
                        cx.notify();
                    }))
                    .into_any_element(),
            ]);
        }
    }

    fn browser_header(&self, title: String, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.))
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .pl(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                Button::new("refresh-browser")
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .label("刷新")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_workbench(cx);
                    })),
            )
    }

    pub(super) fn git_pane(
        &self,
        width: Pixels,
        files: &[ReviewedFile],
        cx: &Context<Self>,
    ) -> Div {
        let query = self
            .bench
            .filter
            .as_ref()
            .map(|e| e.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let mut list = self.git_list(&query, cx);
        let files = files
            .iter()
            .enumerate()
            .filter(|(_, f)| query.is_empty() || f.path.to_lowercase().contains(&query));
        if files.clone().next().is_some() {
            list = list.child(
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px_2()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("会话报告的变更"),
            );
            for (index, file) in files {
                let file = file.clone();
                list = list.child(
                    Button::new(("reported-change", index))
                        .focus_ring(false)
                        .xsmall()
                        .ghost()
                        .w_full()
                        .h(tokens::CONTROL_SM)
                        .min_w_0()
                        .child(
                            tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                                .w_full()
                                .child(
                                    app_icon("icons/hugeicons/file-edit.svg")
                                        .size(tokens::ICON_SM)
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div().min_w_0().flex_1().truncate().child(file.path.clone()),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_document(Document::Reported(file.clone(), None), cx)
                        })),
                );
            }
        }
        let view = self.browser_with_preview(list, width, self.viewing_git_diff(), cx);
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().min_h_0().flex_1().child(view))
            .children(self.change_actions_footer(cx))
    }

    fn toggle_change_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bench.filter.take().is_some() {
            self.bench.filter_subscription = None;
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("按路径过滤…"));
            self.bench.filter_subscription =
                Some(
                    cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    }),
                );
            input.update(cx, |i, cx| i.focus(window, cx));
            self.bench.filter = Some(input);
        }
        cx.notify();
    }

    fn git_list(&self, query: &str, cx: &Context<Self>) -> Div {
        let header = div()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.browser_header("工作树变更".into(), cx)),
            )
            .child(
                icon_button(
                    "filter-changes",
                    "icons/hugeicons/search.svg",
                    px(14.),
                    px(26.),
                    "过滤变更文件",
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_change_filter(window, cx))),
            );
        let mut pane = div().flex().flex_col().child(header);
        if let Some(input) = &self.bench.filter {
            pane = pane.child(Input::new(input).focus_ring(false).small().cleanable(true));
        }
        let git = match &self.bench.git {
            Some(Ok(Some(g))) => g,
            Some(Ok(None)) => return pane.child(status("当前工作目录不在 Git 仓库中", cx)),
            Some(Err(e)) => return pane.child(status(e, cx)),
            None => return pane.child(status("正在读取 Git 状态…", cx)),
        };
        if git.files.is_empty() {
            return pane.child(status("工作树干净", cx));
        }
        let matches = |c: &Change| {
            query.is_empty()
                || c.path.to_string_lossy().to_lowercase().contains(query)
                || c.old_path
                    .as_ref()
                    .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(query))
        };
        let mut visible = 0;
        for (src, group) in [
            (Source::Index, "已暂存"),
            (Source::Working, "未暂存"),
            (Source::Untracked, "未跟踪"),
        ] {
            let changes: Vec<_> = git
                .files
                .iter()
                .filter(|c| c.source == src && matches(c))
                .collect();
            if changes.is_empty() {
                continue;
            }
            visible += changes.len();
            let count = changes.len();
            let totals = changes
                .iter()
                .filter_map(|c| git.line_counts.get(&(src, c.path.clone())))
                .copied()
                .reduce(|(a, d), (b, e)| (a + b, d + e));
            let folded = self.bench.folded_groups.contains(&src);
            let group_id = SharedString::from(format!("git-group-{src:?}"));
            pane = pane.child(
                div()
                    .id(group_id)
                    .key_context(WORKSPACE_CONTROLS)
                    .tab_index(0)
                    .cursor_pointer()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        app_icon(if folded {
                            "icons/hugeicons/arrow-right.svg"
                        } else {
                            "icons/hugeicons/arrow-down.svg"
                        })
                        .size(px(12.)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(format!("{group} ({count})")),
                    )
                    .when_some(totals, |el, (added, removed)| {
                        el.child(line_counts(added, removed, cx))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.bench.folded_groups.remove(&src) {
                            this.bench.folded_groups.insert(src);
                        }
                        cx.notify();
                    })),
            );
            if folded {
                continue;
            }
            for change in changes.into_iter().take(self.bench.git_limit) {
                let selected = matches!(&self.bench.document, Some(Document::Diff(existing) | Document::GitFile(existing)) if existing == change);
                let label = match change.status {
                    '?' | 'A' => "A",
                    'M' => "M",
                    'D' => "D",
                    'R' => "R",
                    'C' => "C",
                    'U' => "U",
                    _ => "T",
                };
                let color = match change.status {
                    'D' | 'U' => cx.theme().danger,
                    'A' | '?' => cx.theme().success,
                    _ => cx.theme().muted_foreground,
                };
                let path = change.path.display().to_string();
                let shown = change
                    .old_path
                    .as_ref()
                    .map(|old| format!("{} → {path}", old.display()))
                    .unwrap_or_else(|| path.clone());
                let hover = cx.theme().secondary;
                let stats = git.line_counts.get(&(src, change.path.clone())).copied();
                let tooltip = shown.clone();
                let change = change.clone();
                pane = pane.child(
                    div()
                        .id(SharedString::from(format!("git-{src:?}-{path}")))
                        .key_context(WORKSPACE_CONTROLS)
                        .tab_index(0)
                        .focus_visible(|s| s.bg(hover))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(selected, |s| s.bg(hover))
                        .flex()
                        .items_center()
                        .h(px(28.))
                        .gap(px(6.))
                        .pl(px(8.))
                        .pr(px(6.))
                        .rounded(crate::ui::tokens::RADIUS_MD)
                        .child(
                            app_icon("icons/hugeicons/file-edit.svg")
                                .size(px(14.))
                                .flex_shrink_0()
                                .text_color(color),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .child(shown),
                        )
                        .when_some(stats.filter(|&(a, d)| a + d > 0), |el, (a, d)| {
                            el.child(line_counts(a, d, cx))
                        })
                        .child(div().text_size(px(11.)).text_color(color).child(label))
                        .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_document(Document::Diff(change.clone()), cx)
                        })),
                );
            }
            if count > self.bench.git_limit {
                pane = pane.child(
                    Button::new(SharedString::from(format!("more-{src:?}")))
                        .focus_ring(false)
                        .small()
                        .ghost()
                        .label("显示更多")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bench.git_limit += BATCH;
                            cx.notify();
                        })),
                );
            }
        }
        if visible == 0 {
            pane.child(status("没有匹配的文件", cx))
        } else {
            pane
        }
    }

    fn document_panel(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let doc = self.bench.document.as_ref().unwrap();
        let path = doc.path();
        let shown = match doc {
            Document::Diff(change) | Document::GitFile(change) if change.old_path.is_some() => {
                format!(
                    "{} → {}",
                    change.old_path.as_ref().unwrap().display(),
                    path.display()
                )
            }
            Document::Mention { root, .. } if self.bench.cwd.as_ref() != Some(root) => {
                root.join(path).display().to_string()
            }
            _ => path.display().to_string(),
        };
        let copy = path.display().to_string();
        let header = div()
            .h(px(34.))
            .flex()
            .items_center()
            .gap(px(4.))
            .px_1()
            .border_b(px(0.5))
            .border_color(cx.theme().border)
            .child(
                icon_button(
                    "back-to-tree",
                    "icons/hugeicons/arrow-left.svg",
                    px(14.),
                    px(26.),
                    "返回列表",
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.bench.document = None;
                    this.bench.preview = None;
                    this.bench.review = None;
                    this.bench.preview_revision += 1;
                    cx.notify();
                })),
            )
            .when(width >= px(360.), |el| {
                el.child(
                    icon_button(
                        "toggle-review-tree",
                        if self.bench.inspector_tree_hidden {
                            "icons/hugeicons/panel-left-open.svg"
                        } else {
                            "icons/hugeicons/panel-left-close.svg"
                        },
                        px(14.),
                        px(24.),
                        if self.bench.inspector_tree_hidden {
                            "显示文件列表"
                        } else {
                            "收起文件列表"
                        },
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bench.inspector_tree_hidden = !this.bench.inspector_tree_hidden;
                        cx.notify();
                    })),
                )
            })
            .child(
                div()
                    .id("copy-review-path")
                    .cursor_pointer()
                    .tooltip(|w, cx| Tooltip::new("复制文件路径").build(w, cx))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    })
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .child(shown),
            )
            .when(matches!(doc, Document::Diff(_)), |v| {
                v.child(self.review_navigation(cx))
            });
        let header = if let Document::Diff(change) | Document::GitFile(change) = doc {
            let is_diff = matches!(doc, Document::Diff(_));
            let patch = change.clone();
            let file = change.clone();
            header.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .bg(cx.theme().secondary)
                    .child(
                        Button::new("show-changed-patch")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .label("差异")
                            .selected(is_diff)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !is_diff {
                                    this.open_document(Document::Diff(patch.clone()), cx)
                                }
                            })),
                    )
                    .child(
                        Button::new("show-changed-file")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .label("文件")
                            .selected(!is_diff)
                            .disabled(change.status == 'D')
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if is_diff {
                                    this.open_document(Document::GitFile(file.clone()), cx)
                                }
                            })),
                    ),
            )
        } else {
            header
        };
        let mut pane = div()
            .min_w_0()
            .flex()
            .flex_col()
            .when(
                self.bench.review.is_some()
                    || matches!(doc, Document::Mention { lines: Some(_), .. }),
                |v| v.size_full(),
            )
            .rounded(px(10.))
            .bg(cx.theme().popover)
            .border(px(0.5))
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(header);
        if let Document::Reported(file, _) = doc {
            for (index, change) in file.changes.iter().enumerate() {
                let key = format!(
                    "reported-file-{}-{}-{index}",
                    self.bench.generation, self.bench.preview_revision
                );
                pane = pane.child(self.file_change(
                    &key,
                    change,
                    diff::FileChangeLayout::UnderFile,
                    cx,
                ));
            }
            return pane;
        }
        let Some(preview) = self.bench.preview.as_ref() else {
            return pane.child(status("正在读取…", cx));
        };
        pane = match preview {
            Err(e) => pane.child(status(e, cx)),
            Ok(Preview::Binary) => pane.child(status("二进制文件暂无文本预览", cx)),
            Ok(Preview::Link(target)) => {
                pane.child(status(&format!("符号链接 → {}", target.display()), cx))
            }
            Ok(Preview::Text { value, truncated }) => {
                let document_key = format!(
                    "workbench-document-{}-{}",
                    self.bench.generation, self.bench.preview_revision
                );
                pane = pane.when(*truncated, |v| v.child(status("仅预览前 128 KiB", cx)));
                if let Document::Diff(change) = doc {
                    if value.trim().is_empty() {
                        pane.child(status("没有文本差异", cx))
                    } else if let Some(review) = &self.bench.review {
                        pane.child(self.review_body(change, review, cx))
                    } else {
                        pane.child(self.render_diff_card(
                            &document_key,
                            diff::DiffHeading::Patch,
                            value,
                            true,
                            cx,
                        ))
                    }
                } else if let Some(code) = &self.bench.addressed
                    && matches!(doc, Document::Mention { .. })
                {
                    pane.child(div().flex_1().min_h_0().child(code.clone()))
                } else if value.is_empty() {
                    pane.child(status("空文件", cx))
                } else {
                    pane.child(transcript::code(&document_key, value, cx))
                }
            }
        };
        pane
    }

    pub(super) fn viewing_git_diff(&self) -> bool {
        matches!(
            self.bench.document,
            Some(Document::Diff(_) | Document::GitFile(_) | Document::Reported(..))
        )
    }
}

fn status(text: &str, cx: &gpui_kit::App) -> Div {
    div()
        .min_w_0()
        .px_2()
        .py(px(6.))
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(text.to_owned())
}

fn line_counts(added: u64, removed: u64, cx: &gpui_kit::App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(crate::ui::tokens::TEXT_MICRO)
        .child(
            div()
                .text_color(cx.theme().success)
                .child(format!("+{added}")),
        )
        .child(
            div()
                .text_color(cx.theme().danger)
                .child(format!("−{removed}")),
        )
}
