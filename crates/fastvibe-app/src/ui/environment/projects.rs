use super::*;
use fastvibe_core::Project;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::popover::Popover;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Scratch,
    Project(Uuid),
    Open,
}

struct Listed {
    project: Project,
    hint: String,
    search: String,
    missing: bool,
}

fn listed(projects: Vec<Project>) -> Vec<Listed> {
    let mut groups: HashMap<&str, Vec<&Project>> = HashMap::new();
    for project in &projects {
        groups.entry(&project.name).or_default().push(project);
    }
    let mut hints = HashMap::new();
    for group in groups.values().filter(|g| g.len() > 1) {
        let parents: Vec<Vec<_>> = group
            .iter()
            .map(|p| {
                p.path
                    .parent()
                    .into_iter()
                    .flat_map(Path::components)
                    .rev()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(s) => Some(s),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        let max = parents.iter().map(Vec::len).max().unwrap_or(0);
        for depth in 1..=max {
            let tails: Vec<String> = parents
                .iter()
                .map(|p| {
                    p[..depth.min(p.len())]
                        .iter()
                        .rev()
                        .collect::<PathBuf>()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            if tails.iter().collect::<HashSet<_>>().len() == group.len() {
                hints.extend(group.iter().zip(tails).map(|(p, hint)| (p.id, hint)));
                break;
            }
        }
        // Users can give two sibling folders the same display name.
        for project in group {
            hints
                .entry(project.id)
                .or_insert_with(|| project.path.display().to_string());
        }
    }
    projects
        .into_iter()
        .map(|project| {
            let hint = hints.remove(&project.id).unwrap_or_default();
            let search =
                format!("{} {} {}", project.name, hint, project.path.display()).to_lowercase();
            Listed {
                project,
                hint,
                search,
                missing: false,
            }
        })
        .collect()
}

pub(in crate::ui) struct ProjectPanel {
    owner: WeakEntity<App>,
    entries: Vec<Listed>,
    selected: Choice,
    highlighted: Choice,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    _changes: Subscription,
}

impl App {
    pub(super) fn project_button(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let snapshot = &self.controller.snapshot;
        let project = snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == snapshot.active_project && !p.scratch);
        let name = project.map_or("无项目", |p| p.name.as_str());
        let checkout = self.controller.active().and_then(|s| s.checkout.as_ref());
        let tip = match (project, checkout) {
            (Some(p), Some(tree)) => format!(
                "{}\n工作树 · {}\n{}",
                p.path.display(),
                tree.branch,
                tree.path.display()
            ),
            (Some(p), None) => p.path.display().to_string(),
            _ => "无项目".into(),
        };
        let button = bar_button("composer-project", "选择项目", compact, cx)
            .max_w_full()
            .accessibility_label(format!("选择项目 · {name}"))
            .tooltip(tip)
            .child(environment_label(
                if checkout.is_some() {
                    "icons/hugeicons/git-fork.svg"
                } else {
                    "icons/hugeicons/folder.svg"
                },
                if checkout.is_some() { 13. } else { 16. },
                (!compact).then(|| name.to_owned()),
            ));
        let panel = self.project_panel.clone();
        let owner = cx.weak_entity();
        Popover::new("composer-project-menu")
            .trigger_style(
                StyleRefinement::default()
                    .min_w_0()
                    .flex_shrink(if compact { 0. } else { 2. }),
            )
            .p_0()
            .anchor(Anchor::BottomLeft)
            .offset(px(8.))
            .open(panel.is_some())
            .trigger(button)
            .on_open_change(move |open, w, cx| {
                let _ = owner.update(cx, |app, cx| {
                    if *open {
                        match app.controller.repo.recent_projects() {
                            Ok(projects) => {
                                let selected = app
                                    .controller
                                    .snapshot
                                    .active_project
                                    .filter(|id| projects.iter().any(|p| p.id == *id))
                                    .map_or(Choice::Scratch, Choice::Project);
                                let owner = cx.weak_entity();
                                app.project_panel =
                                    Some(cx.new(|cx| {
                                        ProjectPanel::new(owner, projects, selected, w, cx)
                                    }));
                            }
                            Err(e) => app.report(e, w, cx),
                        }
                    } else {
                        app.project_panel = None;
                    }
                    cx.notify();
                });
            })
            .content(move |_, _, _| div().children(panel.clone()))
    }

    pub(in crate::ui) fn choose_composer_project(
        &mut self,
        target: Option<Uuid>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.controller.choose_chat_project(target) {
            Ok(()) => {
                self.selection_changed(w, cx);
                self.draft.update(cx, |input, cx| input.focus(w, cx));
            }
            Err(e) => self.report(e, w, cx),
        }
    }
}

impl ProjectPanel {
    fn new(
        owner: WeakEntity<App>,
        projects: Vec<Project>,
        selected: Choice,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("搜索项目…"));
        let changes = cx.subscribe_in(&input, w, |p: &mut Self, _, event, w, cx| match event {
            InputEvent::Change => {
                p.highlighted = p.choices(cx)[0];
                p.scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } => p.choose(p.highlighted, w, cx),
            _ => {}
        });
        let focus = input.clone();
        w.defer(cx, move |w, cx| focus.update(cx, |s, cx| s.focus(w, cx)));
        let entries = listed(projects);
        let scroll = ScrollHandle::new();
        if let Choice::Project(id) = selected
            && let Some(index) = entries.iter().position(|e| e.project.id == id)
        {
            scroll.scroll_to_item(index);
        }
        let paths: Vec<_> = entries
            .iter()
            .map(|e| (e.project.id, e.project.path.clone()))
            .collect();
        let check = cx.background_spawn(async move {
            paths
                .into_iter()
                .filter(|(_, p)| !p.is_dir())
                .map(|(id, _)| id)
                .collect::<HashSet<_>>()
        });
        cx.spawn(async move |weak, cx| {
            let missing = check.await;
            if !missing.is_empty() {
                let _ = weak.update(cx, |panel, cx| {
                    for entry in &mut panel.entries {
                        entry.missing = missing.contains(&entry.project.id);
                    }
                    if !panel.choices(cx).contains(&panel.highlighted) {
                        panel.highlighted = panel.choices(cx)[0];
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        Self {
            owner,
            entries,
            selected,
            highlighted: selected,
            input,
            scroll,
            _changes: changes,
        }
    }

    fn choices(&self, cx: &Context<Self>) -> Vec<Choice> {
        let value = self.input.read(cx).value();
        let q = value.trim().to_lowercase();
        let mut choices = vec![];
        if "无项目".contains(&q) {
            choices.push(Choice::Scratch);
        }
        choices.extend(
            self.entries
                .iter()
                .filter(|e| !e.missing && e.search.contains(&q))
                .map(|e| Choice::Project(e.project.id)),
        );
        choices.push(Choice::Open);
        choices
    }

    fn choose(&self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if !self.choices(cx).contains(&choice) {
            return;
        }
        let owner = self.owner.clone();
        let id = cx.entity_id();
        let selected = self.selected;
        w.defer(cx, move |w, cx| {
            let _ = owner.update(cx, |app, cx| {
                if app
                    .project_panel
                    .as_ref()
                    .is_none_or(|p| p.entity_id() != id)
                {
                    return;
                }
                app.project_panel = None;
                if choice == selected {
                    app.draft.update(cx, |s, cx| s.focus(w, cx));
                } else {
                    match choice {
                        Choice::Scratch => app.choose_composer_project(None, w, cx),
                        Choice::Project(id) => app.choose_composer_project(Some(id), w, cx),
                        Choice::Open => app.choose_project_folder(true, w, cx),
                    }
                }
                cx.notify();
            });
        });
    }

    fn row(
        &self,
        choice: Choice,
        entry: Option<&Listed>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, name, hint, tip, icon) = match entry {
            Some(e) => (
                format!("composer-project-{}", e.project.id),
                e.project.name.as_str(),
                e.hint.as_str(),
                e.project.path.display().to_string(),
                "icons/hugeicons/folder.svg",
            ),
            None if choice == Choice::Open => (
                "open-project-folder".into(),
                "打开项目…",
                if cfg!(target_os = "macos") {
                    "⌘O"
                } else {
                    "Ctrl+O"
                },
                "打开项目文件夹".into(),
                "icons/hugeicons/folder-open.svg",
            ),
            _ => (
                "no-project".into(),
                "无项目",
                "",
                "在独立文件夹中开始对话".into(),
                "icons/hugeicons/folder.svg",
            ),
        };
        let missing = entry.is_some_and(|e| e.missing);
        let muted = cx.theme().muted_foreground;
        let hover_id = SharedString::from(format!("{id}-hover"));
        let row = div()
            .id(SharedString::from(id))
            .role(accesskit::Role::ListBoxOption)
            .aria_label(format!("{name} {hint}"))
            .aria_selected(self.selected == choice)
            .min_w_0()
            .h(px(26.))
            .px(px(8.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(!missing, |el| {
                el.cursor_pointer()
                    .when(choice == self.highlighted, |s| s.bg(cx.theme().secondary))
                    .on_click(cx.listener(move |p, _, w, cx| p.choose(choice, w, cx)))
            })
            .when(missing, |el| {
                el.opacity(0.5)
                    .aria_label(format!("{name} {hint}，文件夹缺失"))
            })
            .tooltip(move |_, cx| {
                cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(tip.clone()))
                    .into()
            })
            .child(
                app_icon(icon)
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(muted),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .when(self.selected == choice, |d| {
                        d.font_weight(FontWeight::MEDIUM)
                    })
                    .child(name.to_owned()),
            )
            .when(choice == Choice::Open, |d| d.child(div().flex_1()))
            .when(!hint.is_empty(), |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(hint.to_owned()),
                )
            })
            .when(choice != Choice::Open, |d| d.child(div().flex_1()))
            .when(missing, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child("未找到"),
                )
            })
            .when(self.selected == choice, |d| {
                d.child(
                    app_icon("icons/hugeicons/check.svg")
                        .size(px(14.))
                        .flex_shrink_0(),
                )
            });
        div()
            .id(hover_id)
            .when(!missing, |el| {
                el.on_hover(cx.listener(move |p, over, _, cx| {
                    if *over && p.highlighted != choice {
                        p.highlighted = choice;
                        cx.notify();
                    }
                }))
            })
            .child(row)
    }
}

impl Render for ProjectPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.input.read(cx).value().trim().to_lowercase();
        let shown: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.search.contains(&q))
            .collect();
        let indices: Vec<_> = shown.iter().map(|e| e.project.id).collect();
        let open = self.row(Choice::Open, None, cx);
        let scratch = "无项目".contains(&q);
        let muted = cx.theme().muted_foreground;
        let rule = || div().h(px(1.)).mx(px(2.)).bg(cx.theme().border);
        let search = Input::new(&self.input)
            .focus_ring(false)
            .appearance(false)
            .bordered(false)
            .cleanable(false)
            .aria_label("搜索项目")
            .w_full()
            .prefix(
                app_icon("icons/hugeicons/search.svg")
                    .size(px(14.))
                    .text_color(muted),
            );
        div()
            .w(px(248.))
            .max_w(w.viewport_size().width - px(16.))
            .flex()
            .flex_col()
            .min_h_0()
            .capture_key_down(cx.listener(move |p, e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers.modified()
                    || !matches!(e.keystroke.key.as_str(), "up" | "down")
                    || p.input
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                {
                    return;
                }
                let choices = p.choices(cx);
                let pos = choices
                    .iter()
                    .position(|i| *i == p.highlighted)
                    .unwrap_or(0);
                let next = if e.keystroke.key == "up" {
                    (pos + choices.len() - 1) % choices.len()
                } else {
                    (pos + 1) % choices.len()
                };
                p.highlighted = choices[next];
                if let Choice::Project(id) = p.highlighted
                    && let Some(index) = indices.iter().position(|&i| i == id)
                {
                    p.scroll.scroll_to_item(index);
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(36.))
                    .px(px(6.))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(search),
            )
            .child(
                div()
                    .id("composer-project-choices")
                    .role(accesskit::Role::ListBox)
                    .p(px(5.))
                    .flex()
                    .flex_col()
                    .when(scratch, |d| {
                        d.child(self.row(Choice::Scratch, None, cx)).child(rule())
                    })
                    .when(!shown.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(8.))
                                .h(px(25.))
                                .flex()
                                .items_center()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child("最近"),
                        )
                        .child(
                            div()
                                .id("project-options")
                                .max_h(
                                    px(288.)
                                        .min((w.viewport_size().height - px(150.)).max(px(56.))),
                                )
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .children(
                                    shown.iter().map(|e| {
                                        self.row(Choice::Project(e.project.id), Some(e), cx)
                                    }),
                                ),
                        )
                        .child(rule())
                    })
                    .when(
                        shown.is_empty() && !scratch && !self.entries.is_empty(),
                        |d| {
                            d.child(
                                div()
                                    .px(px(8.))
                                    .py(px(5.))
                                    .text_size(px(13.))
                                    .text_color(muted)
                                    .child("没有匹配的项目"),
                            )
                        },
                    )
                    .child(open),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn identically_named_projects_keep_their_shortest_distinct_parent_paths() {
        let project = |name: &str, path: &str| Project {
            id: Uuid::new_v4(),
            name: name.into(),
            path: PathBuf::from(path),
            scratch: false,
            checkout: Default::default(),
            worktree_settings: Default::default(),
            archived: false,
        };
        let entries = listed(vec![
            project("api", "/work/web/api"),
            project("api", "/home/web/api"),
            project("docs", "/one/docs"),
            project("Renamed", "/work/server"),
            project("Renamed", "/work/client"),
        ]);
        assert_eq!(
            entries[0].hint,
            Path::new("work").join("web").to_string_lossy()
        );
        assert_eq!(
            entries[1].hint,
            Path::new("home").join("web").to_string_lossy()
        );
        assert!(entries[0].search.contains("work"));
        assert!(!entries[1].search.contains("work"));
        assert!(entries[2].hint.is_empty());
        assert_eq!(entries[3].hint, "/work/server");
        assert_eq!(entries[4].hint, "/work/client");
    }
}
