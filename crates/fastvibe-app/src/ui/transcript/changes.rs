//! A settled turn keeps its recorded patches inline. Repository actions use
//! paths from the original run that still belong to the current worktree.
use super::*;
use fastvibe_app::presentation::{ReviewedFile, TurnEdits};
use gpui_kit::component::FocusableExt;

const PREVIEW_FILES: usize = 3;
type Counts = (usize, usize);

pub(in crate::ui) struct TurnChanges {
    revision: i64,
    report: Option<Report>,
}

struct Report {
    directory: Option<PathBuf>,
    root: Option<PathBuf>,
    files: Vec<(Arc<ReviewedFile>, Option<Counts>)>,
    counts: Option<Counts>,
    tools: HashMap<(usize, usize), Counts>,
}

impl Report {
    fn new(mut edits: TurnEdits, directory: Option<PathBuf>, root: Option<PathBuf>) -> Self {
        let tools = edits.measure_tools();
        let files = edits.files(directory.as_deref(), root.as_deref());
        let mut files: Vec<_> = files
            .into_iter()
            .map(|file| {
                let counts = file.counts();
                (Arc::new(file), counts)
            })
            .collect();
        files.sort_by_key(|(_, count)| std::cmp::Reverse(count.map_or(0, |(a, d)| a + d)));
        let counts = files.iter().try_fold((0, 0), |(a, d), (_, count)| {
            count.map(|(x, y)| (a + x, d + y))
        });
        Self {
            tools,
            directory,
            root,
            files,
            counts,
        }
    }
}

impl App {
    pub(super) fn edit_line_counts(&self, run: Uuid, tool: usize, file: usize) -> Option<Counts> {
        self.turn_changes
            .get(&run)?
            .report
            .as_ref()?
            .tools
            .get(&(tool, file))
            .copied()
    }

    pub(super) fn prepare_turn_changes(&mut self, run: Uuid, cx: &mut Context<Self>) {
        let Some(revision) = self.controller.edit_revision(run) else {
            return;
        };
        if self
            .turn_changes
            .get(&run)
            .is_some_and(|entry| entry.revision == revision || entry.report.is_none())
        {
            return;
        }
        let Some(turn) = self
            .controller
            .view
            .as_ref()
            .and_then(|v| v.runs.iter().find(|r| r.run_id == run))
        else {
            return;
        };
        let edits = TurnEdits::capture(&turn.view);
        let previous = self
            .turn_changes
            .get(&run)
            .and_then(|slot| slot.report.as_ref());
        let directory = previous
            .map(|r| r.directory.clone())
            .unwrap_or_else(|| self.controller.repo.run_directory(run).ok().flatten());
        let known_root = previous.map(|r| r.root.clone());
        self.turn_changes.insert(
            run,
            TurnChanges {
                revision,
                report: None,
            },
        );
        let work = cx.background_spawn(async move {
            let root = known_root.unwrap_or_else(|| {
                directory
                    .as_deref()
                    .and_then(|cwd| fastvibe_core::worktree::repository_root(cwd).ok().flatten())
            });
            Report::new(edits, directory, root)
        });
        cx.spawn(async move |weak, cx| {
            let report = work.await;
            let _ = weak.update(cx, |app, cx| {
                if let Some(slot) = app.turn_changes.get_mut(&run)
                    && slot.revision == revision
                {
                    slot.report = Some(report);
                    if let Some(i) = app
                        .display_rows
                        .iter()
                        .position(|r| *r == DisplayRow::FileChanges { run_id: run })
                    {
                        app.scroller
                            .update(cx, |s, cx| s.remeasure_items(i..i + 1, cx));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn turn_files_card(&self, run: Uuid, cx: &Context<Self>) -> AnyElement {
        let Some(report) = self
            .turn_changes
            .get(&run)
            .and_then(|entry| entry.report.as_ref())
        else {
            return note("正在整理本轮文件变更…", cx).into_any_element();
        };
        let Some((first, _)) = report.files.first() else {
            return Empty.into_any_element();
        };
        let root = self
            .current_worktree()
            .map(|t| t.root.as_path())
            .filter(|p| Some(*p) == report.root.as_deref());
        let tracked: HashSet<_> = root
            .into_iter()
            .flat_map(|root| {
                report
                    .files
                    .iter()
                    .filter_map(move |(f, _)| f.tracked_path(root).map(|p| root.join(p)))
            })
            .collect();
        let (review, path) = report
            .files
            .iter()
            .find_map(|(file, _)| Some((file.clone(), Some(file.tracked_path(root?)?.to_owned()))))
            .unwrap_or((first.clone(), None));
        let mut actions = div().ml_auto().flex().gap(px(6.)).child(
            Button::new(SharedString::from(format!("turn-review-{run}")))
                .focus_ring(false)
                .xsmall()
                .outline()
                .h(px(26.))
                .px(px(9.))
                .rounded(tokens::RADIUS_MD)
                .accessibility_label("审阅")
                .child(tokens::button_label("审阅", tokens::TEXT_CAPTION))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.review_turn_file((*review).clone(), path.clone(), cx);
                })),
        );
        if !tracked.is_empty() {
            actions = actions.child(
                Button::new(SharedString::from(format!("turn-commit-{run}")))
                    .focus_ring(false)
                    .xsmall()
                    .primary()
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(tokens::RADIUS_MD)
                    .accessibility_label("提交")
                    .child(tokens::button_label("提交", tokens::TEXT_CAPTION))
                    .disabled(self.switch_in_progress_here())
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.open_commit_dialog(Some(tracked.clone()), w, cx)
                    })),
            );
        }
        let label = if report.files.iter().any(|(f, _)| f.unnamed) {
            "本轮文件变更".to_owned()
        } else {
            format!("已更改 {} 个文件", report.files.len())
        };
        let show_all_key = format!("turn-more-files-{run}");
        let show_all = self.expanded_details.contains(&show_all_key);
        let mut card = div()
            .key_context(WORKSPACE_CONTROLS)
            .w_full()
            .min_w_0()
            .p(px(8.))
            .mb(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(12.))
            .border(px(0.5))
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow(palette::card_shadow(cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(10.))
                    .gap_y(px(6.))
                    .px(px(4.))
                    .pt(px(2.))
                    .pb(px(6.))
                    .text_size(px(13.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(label))
                    .when_some(report.counts, |r, counts| r.child(line_counts(counts, cx)))
                    .child(actions),
            );
        for (file, counts) in
            report
                .files
                .iter()
                .take(if show_all { usize::MAX } else { PREVIEW_FILES })
        {
            let key = format!("turn-file-{run}-{}-{}", file.unnamed, file.path);
            let open = self.expanded_details.contains(&key);
            let shown = report
                .directory
                .as_ref()
                .and_then(|root| Path::new(&file.path).strip_prefix(root).ok())
                .and_then(Path::to_str)
                .unwrap_or(&file.path);
            let end = shown.rfind(std::path::is_separator).map_or(0, |i| i + 1);
            let path = StyledText::new(shown.to_owned()).with_highlights(
                [(
                    0..end,
                    HighlightStyle {
                        color: Some(cx.theme().muted_foreground),
                        ..Default::default()
                    },
                )]
                .into_iter()
                .filter(|(range, _)| !range.is_empty()),
            );
            let toggle = key.clone();
            card = card.child(
                Button::new(SharedString::from(key.clone()))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .w_full()
                    .min_w_0()
                    .h(tokens::CONTROL_MD)
                    .px(px(6.))
                    .rounded(tokens::RADIUS_MD)
                    .when(open, |b| b.bg(cx.theme().secondary))
                    .accessibility_label(format!(
                        "{} {shown}",
                        if open { "收起差异" } else { "展开差异" }
                    ))
                    .tooltip(shown.to_owned())
                    .child(
                        tokens::button_row(tokens::TEXT_CAPTION, px(8.))
                            .w_full()
                            .child(
                                app_icon(file_icon(shown))
                                    .size(tokens::ICON_MD)
                                    .flex_shrink_0(),
                            )
                            .child(div().min_w_0().flex_1().truncate().child(path))
                            .when_some(*counts, |r, counts| r.child(line_counts(counts, cx))),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.toggle_step(&toggle, cx))),
            );
            if open {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .px(px(6.))
                        .pt(px(4.))
                        .pb(px(8.))
                        .children(file.changes.iter().enumerate().map(|(i, change)| {
                            self.file_change(
                                &format!("{key}-{i}"),
                                change,
                                diff::FileChangeLayout::UnderFile,
                                cx,
                            )
                        })),
                );
            }
        }
        if report.files.len() > PREVIEW_FILES {
            let label = if show_all {
                "收起文件列表".to_owned()
            } else {
                format!("另有 {} 个文件", report.files.len() - PREVIEW_FILES)
            };
            card = card.child(
                Button::new(SharedString::from(show_all_key.clone()))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .w_full()
                    .h(tokens::CONTROL_MD)
                    .px(px(6.))
                    .rounded(tokens::RADIUS_MD)
                    .text_color(cx.theme().muted_foreground)
                    .accessibility_label(label.clone())
                    .child(
                        tokens::button_row(tokens::TEXT_CAPTION, px(8.))
                            .w_full()
                            .child(
                                app_icon(if show_all {
                                    "icons/hugeicons/arrow-up.svg"
                                } else {
                                    "icons/hugeicons/arrow-down.svg"
                                })
                                .size(tokens::ICON_MD),
                            )
                            .child(label),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.toggle_step(&show_all_key, cx))),
            );
        }
        card.into_any_element()
    }
}

pub(super) fn file_icon(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" => {
            "icons/hugeicons/image.svg"
        }
        "rs" | "ts" | "tsx" | "js" | "jsx" | "css" | "html" | "sh" | "py" | "go" | "cpp" | "c"
        | "h" | "json" | "toml" | "yaml" | "yml" => "icons/hugeicons/file-code.svg",
        _ => "icons/hugeicons/file-edit.svg",
    }
}

pub(super) fn line_counts((added, removed): Counts, cx: &gpui_kit::App) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .gap(px(4.))
        .font_features(tabular_numbers())
        .text_size(crate::ui::tokens::TEXT_CAPTION)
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

#[cfg(test)]
mod tests {
    use super::{Report, TurnEdits};
    use fastvibe_core::harness::{
        ToolStatus,
        model::{Change, FileChange, FileChangeKind, NormalizedEvent, ToolView, ViewState},
    };
    use std::path::Path;

    #[test]
    fn turn_review_ranks_real_edits_preserves_ties_and_matches_tool_paths_to_git() {
        let root = Path::new("/workspace");
        let cwd = root.join("src");
        let mut view = ViewState::default();
        let mut tool = ToolView::new("edit".into());
        tool.status = ToolStatus::Completed;
        for (path, added) in [
            ("first.txt", 1),
            ("second.txt", 1),
            ("one space.txt", 7),
            ("large.rs", 12),
        ] {
            tool.files.push(FileChange {
                path: path.into(),
                old_path: None,
                kind: FileChangeKind::Add,
                diff: None,
                before: None,
                after: Some("line\n".repeat(added)),
            });
        }
        view.apply(&NormalizedEvent::root(Change::Tool(Box::new(tool))));
        let patch = "diff --git a/src/one space.txt b/src/one space.txt\n--- /dev/null\n+++ b/src/one space.txt\n@@ -0,0 +1,3 @@\n+1\n+2\n+3\n";
        view.apply(&NormalizedEvent::root(Change::Diff {
            id: "turn".into(),
            diff: patch.into(),
            files: vec![],
        }));
        let report = Report::new(TurnEdits::capture(&view), Some(cwd), Some(root.into()));
        assert_eq!(report.counts, Some((17, 0)));
        assert_eq!(report.tools[&(0, 2)], (7, 0));
        let paths: Vec<_> = report
            .files
            .iter()
            .map(|(f, _)| f.tracked_path(root).unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                "src/large.rs",
                "src/one space.txt",
                "src/first.txt",
                "src/second.txt"
            ]
        );
        let consolidated = &report.files[1].0;
        assert_eq!(consolidated.changes.len(), 1);
        assert_eq!(consolidated.changes[0].diff.as_deref(), Some(patch));
        assert!(
            consolidated
                .tracked_path(Path::new("/different/worktree"))
                .is_none()
        );
    }
}
