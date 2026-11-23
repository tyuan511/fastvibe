//! The collapsed execution row describes only the work inside that group.
use super::*;
use fastvibe_core::harness::ToolStatus;

#[derive(Default)]
pub struct StepSummary {
    pub label: String,
    pub failed: usize,
    pub running: bool,
    pub duration_ms: Option<u64>,
    pub latest_icons: Vec<StepIcon>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepIcon {
    Thinking,
    ApprovalReview,
    Tool(ToolKind),
    Delete,
    Move,
    SwitchMode,
}

impl StepIcon {
    pub fn for_activity(activity: &Activity) -> Self {
        if activity.kind == "approvalReview" {
            Self::ApprovalReview
        } else {
            Self::Tool(ToolKind::Other)
        }
    }

    pub fn for_tool(tool: &ToolView) -> Self {
        let kind = effective_tool_kind(tool);
        if kind == ToolKind::FileChange && !tool.files.is_empty() {
            if tool.files.iter().all(|f| f.kind == FileChangeKind::Delete) {
                return Self::Delete;
            }
            if tool.files.iter().all(|f| f.kind == FileChangeKind::Move) {
                return Self::Move;
            }
        }
        if matches!(tool.name.as_str(), "EnterPlanMode" | "ExitPlanMode") {
            return Self::SwitchMode;
        }
        Self::Tool(kind)
    }
}

/// A shared verb and target for the card, retaining multiline commands for its tooltip.
pub fn tool_heading(tool: &ToolView, root: Option<&std::path::Path>) -> (String, Option<String>) {
    let icon = StepIcon::for_tool(tool);
    let done = tool.display_status() == ToolStatus::Completed;
    let words = match icon {
        StepIcon::Tool(ToolKind::Command) => {
            if let Some(command) = tool_output::command(tool) {
                return (
                    (if done { "运行了" } else { "运行" }).into(),
                    Some(command.to_owned()),
                );
            }
            None
        }
        StepIcon::Tool(ToolKind::Read) => Some(("读取", "读取了")),
        StepIcon::Tool(ToolKind::FileChange) => Some(("编辑", "编辑了")),
        StepIcon::Tool(ToolKind::ListFiles) => Some(("查看目录", "查看了目录")),
        StepIcon::Delete => Some(("删除", "删除了")),
        StepIcon::Move => Some(("移动", "移动了")),
        _ => None,
    };
    if let Some((verb, past)) = words
        && let Some(path) = tool
            .files
            .first()
            .map(|f| f.path.as_str())
            .or_else(|| tool_output::read_path(tool))
    {
        let path = root
            .and_then(|p| std::path::Path::new(path).strip_prefix(p).ok())
            .map(|p| {
                if p.as_os_str().is_empty() {
                    root.and_then(std::path::Path::file_name)
                        .and_then(|n| n.to_str())
                        .unwrap_or(path)
                } else {
                    p.to_str().unwrap_or(path)
                }
            })
            .unwrap_or(path);
        let target = if tool.files.len() > 1 {
            format!("{path} 等 {} 个文件", tool.files.len())
        } else {
            path.into()
        };
        return ((if done { past } else { verb }).into(), Some(target));
    }
    let title = tool_summary(tool);
    match title.split_once(" · ") {
        Some((name, target)) => (name.into(), Some(target.into())),
        None => (title, None),
    }
}

pub fn step_time(ms: u64, live: bool) -> String {
    match ms {
        0..1000 if !live => format!("{}ms", ms.max(1)),
        0..60_000 => format!("{}.{}s", ms / 1000, ms / 100 % 10),
        60_000..3_600_000 => format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60),
        3_600_000..86_400_000 => format!("{}h {:02}m", ms / 3_600_000, ms / 60_000 % 60),
        _ => format!("{}d {}h", ms / 86_400_000, ms / 3_600_000 % 24),
    }
}

/// The heading shown on a thought's folded row and on the active group's summary.
pub fn thought_title(markdown: &str) -> Option<String> {
    let first = markdown.trim().lines().next()?;
    let bold = ["**", "__"].iter().find_map(|mark| {
        first
            .strip_prefix(mark)?
            .split_once(mark)
            .map(|(heading, _)| heading)
    });
    let heading = bold.unwrap_or_else(|| {
        first
            .char_indices()
            .find(|(_, ch)| matches!(ch, '.' | '!' | '?' | '。' | '！' | '？'))
            .map_or(first, |(offset, ch)| &first[..offset + ch.len_utf8()])
    });
    let title = heading.replace(['*', '_', '`', '#', '>'], "");
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Edit,
    Create,
    Delete,
    Move,
    Search,
    Fetch,
    Execute,
    List,
    Think,
    Task,
    Other,
}
struct Part<'a> {
    kind: Kind,
    count: usize,
    paths: Vec<&'a str>,
    unknown: usize,
    description: Option<&'a str>,
    added: usize,
    removed: usize,
}

impl<'a> Part<'a> {
    fn file(&mut self, path: Option<&'a str>) {
        if let Some(path) = path.filter(|s| !s.is_empty()) {
            if !self.paths.contains(&path) {
                self.paths.push(path);
            }
        } else {
            self.unknown += 1;
        }
    }

    fn text(&self) -> String {
        let n = self.count;
        let verb = match self.kind {
            Kind::Read => "读取",
            Kind::Edit => "修改",
            Kind::Create => "创建",
            Kind::Delete => "删除",
            Kind::Move => "移动",
            Kind::Execute => {
                return self
                    .description
                    .filter(|_| n == 1)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("执行 {n} 条命令"));
            }
            Kind::List => return format!("查看 {n} 个目录"),
            Kind::Search => return format!("搜索 {n} 次"),
            Kind::Fetch => return format!("读取 {n} 个网页"),
            Kind::Task => return format!("处理 {n} 项任务"),
            Kind::Think => return "思考".into(),
            Kind::Other => return format!("执行 {n} 个步骤"),
        };
        let paths = &self.paths;
        let files = paths.len() + self.unknown;
        let basename = |path: &'a str| path.rsplit(['/', '\\']).next().unwrap_or(path);
        let shown = paths.iter().take(2).copied().collect::<Vec<_>>();
        let names = if shown.len() == 2 && basename(shown[0]) == basename(shown[1]) {
            // Show just enough parent directories to tell two equal basenames apart.
            let a = shown[0].rsplit(['/', '\\']).collect::<Vec<_>>();
            let b = shown[1].rsplit(['/', '\\']).collect::<Vec<_>>();
            let depth = a.iter().zip(&b).take_while(|(a, b)| a == b).count() + 1;
            [a, b]
                .map(|parts| {
                    parts[..depth.min(parts.len())]
                        .iter()
                        .rev()
                        .copied()
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .join("、")
        } else {
            shown
                .iter()
                .map(|p| basename(p))
                .collect::<Vec<_>>()
                .join("、")
        };
        let mut text = if names.is_empty() {
            format!("{verb} {files} 个文件")
        } else if files > shown.len() {
            format!("{verb} {names} 等 {files} 个文件")
        } else {
            format!("{verb} {names}")
        };
        if self.added != 0 || self.removed != 0 {
            text.push_str(&format!(" +{} −{}", self.added, self.removed));
        }
        text
    }
}

fn part<'a, 'p>(parts: &'p mut Vec<Part<'a>>, kind: Kind) -> &'p mut Part<'a> {
    let index = parts
        .iter()
        .position(|p| p.kind == kind)
        .unwrap_or_else(|| {
            parts.push(Part {
                kind,
                count: 0,
                paths: vec![],
                unknown: 0,
                description: None,
                added: 0,
                removed: 0,
            });
            parts.len() - 1
        });
    parts[index].count += 1;
    &mut parts[index]
}

impl StepSummary {
    fn remember_icon(&mut self, icon: StepIcon) {
        // MCP and generic activity share the wrench in the transcript.
        let icon = match icon {
            StepIcon::Tool(ToolKind::Mcp) => StepIcon::Tool(ToolKind::Other),
            other => other,
        };
        self.latest_icons.retain(|previous| previous != &icon);
        self.latest_icons.push(icon);
        if self.latest_icons.len() > 3 {
            self.latest_icons.remove(0);
        }
    }

    pub fn for_items(view: &ViewState, items: &[StepItem]) -> Self {
        Self::with_counts(view, items, false, |tool, i| {
            file_change_counts(&view.tools[tool].value.files[i])
        })
    }

    pub fn with_counts(
        view: &ViewState,
        items: &[StepItem],
        latest_in_live_turn: bool,
        counts: impl Fn(usize, usize) -> Option<(usize, usize)>,
    ) -> Self {
        Self::with_times(view, items, latest_in_live_turn, counts, |_| None)
    }

    pub fn with_times(
        view: &ViewState,
        items: &[StepItem],
        latest_in_live_turn: bool,
        counts: impl Fn(usize, usize) -> Option<(usize, usize)>,
        observed: impl Fn(usize) -> Option<u64>,
    ) -> Self {
        let mut parts = vec![];
        let mut group_labels = Vec::new();
        let mut summary = Self {
            duration_ms: Some(0),
            ..Default::default()
        };
        let created: BTreeSet<&str> = items
            .iter()
            .filter_map(|step| match step {
                StepItem::Tool { index, .. } => Some(&view.tools[*index].value.files),
                _ => None,
            })
            .flatten()
            .filter(|f| f.kind == FileChangeKind::Add)
            .map(|f| f.path.as_str())
            .collect();
        let mut thought = None;
        for item in items {
            let (duration, running, failed) = match *item {
                StepItem::Tool { index, .. } => {
                    let t = &view.tools[index].value;
                    if let Some(label) = t.group_label.as_deref()
                        && !group_labels.contains(&label)
                    {
                        group_labels.push(label);
                    }
                    let kind = effective_tool_kind(t);
                    summary.remember_icon(StepIcon::for_tool(t));
                    match kind {
                        ToolKind::Read => {
                            part(&mut parts, Kind::Read).file(tool_output::read_path(t))
                        }
                        ToolKind::FileChange if !t.files.is_empty() => {
                            for (file_index, f) in t.files.iter().enumerate() {
                                let p = part(
                                    &mut parts,
                                    match f.kind {
                                        FileChangeKind::Delete => Kind::Delete,
                                        FileChangeKind::Move => Kind::Move,
                                        _ if created.contains(f.path.as_str()) => Kind::Create,
                                        _ => Kind::Edit,
                                    },
                                );
                                p.file(Some(&f.path));
                                if let Some((added, removed)) = counts(index, file_index) {
                                    p.added += added;
                                    p.removed += removed;
                                }
                            }
                        }
                        ToolKind::FileChange => {
                            part(&mut parts, Kind::Edit).file(tool_output::read_path(t))
                        }
                        ToolKind::Command => {
                            part(&mut parts, Kind::Execute).description = t
                                .input
                                .as_ref()
                                .and_then(|args| args["description"].as_str())
                                .filter(|s| !s.trim().is_empty());
                        }
                        _ => {
                            part(
                                &mut parts,
                                match kind {
                                    ToolKind::Search => Kind::Search,
                                    ToolKind::Fetch => Kind::Fetch,
                                    ToolKind::ListFiles => Kind::List,
                                    ToolKind::Agent => Kind::Task,
                                    _ => Kind::Other,
                                },
                            );
                        }
                    };
                    (
                        t.reported_duration().or_else(|| observed(index)),
                        matches!(
                            t.display_status(),
                            ToolStatus::Pending | ToolStatus::Running
                        ),
                        t.display_status() == ToolStatus::Failed,
                    )
                }
                StepItem::Thinking {
                    message_index,
                    block_index,
                    ..
                } => {
                    summary.remember_icon(StepIcon::Thinking);
                    part(&mut parts, Kind::Think);
                    let m = &view.messages[message_index].value;
                    thought = match &m.blocks[block_index] {
                        ContentBlock::Thinking { text, .. } => Some(text.as_str()),
                        _ => None,
                    };
                    (None, m.state.is_active() && !m.final_, false)
                }
                StepItem::Task { index, .. } => {
                    summary.remember_icon(StepIcon::Tool(ToolKind::Agent));
                    part(&mut parts, Kind::Task);
                    let t = &view.tasks[index].value;
                    (
                        t.duration_ms,
                        matches!(t.state, TaskState::Running | TaskState::Pending),
                        t.state == TaskState::Failed,
                    )
                }
                StepItem::Activity { index, .. } => {
                    let a = &view.activities[index].value;
                    summary.remember_icon(StepIcon::for_activity(a));
                    part(&mut parts, Kind::Other);
                    (
                        a.progress.as_ref().and_then(|p| p.elapsed_ms),
                        matches!(a.state, TaskState::Running | TaskState::Pending),
                        a.state == TaskState::Failed,
                    )
                }
                StepItem::ToolOutput { index, .. } => {
                    summary.remember_icon(StepIcon::Tool(ToolKind::Command));
                    part(&mut parts, Kind::Other);
                    let m = &view.messages[index].value;
                    (None, m.state.is_active(), m.state == RunState::Failed)
                }
                StepItem::ForwardedPrompt { .. } => (None, false, false),
            };
            summary.duration_ms = summary
                .duration_ms
                .zip(duration)
                .map(|(a, b)| a.saturating_add(b));
            summary.running |= running;
            summary.failed += usize::from(failed);
        }
        let use_group_labels = !group_labels.is_empty();
        let mut labels: Vec<_> = group_labels.into_iter().map(str::to_owned).collect();
        labels.extend(
            parts
                .iter()
                .filter(|p| match p.kind {
                    Kind::Read | Kind::Search | Kind::Fetch => !use_group_labels,
                    Kind::Think => parts.len() == 1,
                    _ => true,
                })
                .map(Part::text),
        );
        if (summary.running || latest_in_live_turn)
            && let Some(heading) = thought.and_then(thought_title)
        {
            labels.push(heading);
        }
        if labels.is_empty() {
            labels.push("执行过程".into());
        }
        summary.label = labels.join(" · ");
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_and_final_tool_times_follow_the_same_units_as_the_card() {
        for (ms, live, label) in [
            (0, false, "1ms"),
            (404, false, "404ms"),
            (404, true, "0.4s"),
            (1999, false, "1.9s"),
            (125_100, true, "2m 05s"),
            (11_520_000, false, "3h 12m"),
            (187_200_000, false, "2d 4h"),
        ] {
            assert_eq!(step_time(ms, live), label);
        }
    }

    #[test]
    fn tool_heading_uses_recorded_paths_operation_and_effective_status() {
        let root = Some(std::path::Path::new("/repo"));
        let mut tool = ToolView::new("call".into());
        tool.kind = ToolKind::FileChange;
        tool.status = ToolStatus::Completed;
        let file = |path: &str| FileChange {
            path: path.into(),
            old_path: None,
            kind: FileChangeKind::Move,
            diff: None,
            before: None,
            after: None,
        };
        tool.files = vec![file("/repo/src/a"), file("/repo/src/b")];
        assert_eq!(
            tool_heading(&tool, root),
            ("移动了".into(), Some("src/a 等 2 个文件".into()))
        );
        for f in &mut tool.files {
            f.kind = FileChangeKind::Delete;
        }
        tool.status = ToolStatus::Stopped;
        tool.exit_code = Some(130);
        assert_eq!(tool.display_status(), ToolStatus::Stopped);
        assert_eq!(tool_heading(&tool, root).0, "删除");
        tool.files[0].kind = FileChangeKind::Update;
        assert_eq!(tool_heading(&tool, root).0, "编辑");
        tool.status = ToolStatus::Completed;
        assert_eq!(tool.display_status(), ToolStatus::Failed);
        assert_eq!(tool_heading(&tool, root).0, "编辑");
        tool.exit_code = None;
        tool.files.clear();
        tool.name = "Read".into();
        tool.kind = ToolKind::Other;
        tool.input = Some(json!({"file_path":"/repo2/lib"}));
        assert_eq!(
            tool_heading(&tool, root),
            ("读取了".into(), Some("/repo2/lib".into()))
        );
    }

    #[test]
    fn folded_thought_uses_the_heading_or_first_sentence_in_both_languages() {
        assert_eq!(
            thought_title("\n__核对布局__ 从按钮开始。").as_deref(),
            Some("核对布局")
        );
        assert_eq!(
            thought_title("先查源码。接着看图标。").as_deref(),
            Some("先查源码。")
        );
        assert_eq!(
            thought_title("Review the `diff`! Then test.").as_deref(),
            Some("Review the diff!")
        );
        assert_eq!(thought_title("##  "), None);
    }

    #[test]
    fn summaries_deduplicate_file_names_keep_work_order_and_count_only_known_times() {
        let mut view = ViewState::default();
        let mut items = vec![];
        let mut add = |kind, path: Option<&str>, status, duration_ms, files| {
            let index = view.tools.len();
            let mut t = ToolView::new(index.to_string());
            t.kind = kind;
            t.status = status;
            t.duration_ms = duration_ms;
            t.input = path.map(|p| json!({"file_path":p}));
            t.files = files;
            view.tools.push(Scoped {
                scope: Scope::default(),
                value: t,
            });
            items.push(StepItem::Tool {
                run_id: Uuid::nil(),
                index,
            });
        };
        for path in ["src/lib.rs", "other/lib.rs", "src/lib.rs"] {
            add(
                ToolKind::Read,
                Some(path),
                ToolStatus::Completed,
                Some(90),
                vec![],
            );
        }
        let file = |kind, before: Option<&str>, after: Option<&str>| FileChange {
            kind,
            path: "lib.rs".into(),
            old_path: None,
            diff: None,
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
        };
        add(
            ToolKind::FileChange,
            None,
            ToolStatus::Completed,
            Some(80),
            vec![file(FileChangeKind::Add, None, Some("a\nb"))],
        );
        add(ToolKind::Command, None, ToolStatus::Failed, Some(7), vec![]);
        add(
            ToolKind::FileChange,
            None,
            ToolStatus::Completed,
            Some(10),
            vec![file(FileChangeKind::Update, Some("a\nb"), Some("a\nc"))],
        );
        let summary = StepSummary::for_items(&view, &items);
        assert_eq!(
            summary.label,
            "读取 src/lib.rs、other/lib.rs · 创建 lib.rs +3 −1 · 执行 1 条命令"
        );
        assert_eq!(
            summary.latest_icons,
            [ToolKind::Read, ToolKind::Command, ToolKind::FileChange].map(StepIcon::Tool)
        );
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.duration_ms, Some(367));
        view.tools[0].value.duration_ms = None;
        view.tools[0].value.status = ToolStatus::Running;
        let summary = StepSummary::for_items(&view, &items);
        assert_eq!(summary.duration_ms, None);
        assert!(summary.running);
        view.tools[0].value.group_label = Some("检查入口".into());
        view.tools[1].value.group_label = Some("检查入口".into());
        view.tools[2].value.group_label = Some("比对配置".into());
        let summary = StepSummary::for_items(&view, &items);
        assert_eq!(
            summary.label,
            "检查入口 · 比对配置 · 创建 lib.rs +3 −1 · 执行 1 条命令"
        );
        assert_eq!(summary.failed, 1);
        assert!(summary.running);
    }
}
