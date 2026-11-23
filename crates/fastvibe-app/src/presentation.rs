//! Pure projection helpers shared by UI and non-GUI tests.
pub mod ending;
mod events;
pub mod file_refs;
mod files;
pub mod outline;
mod permission;
pub mod pictures;
pub use permission::{
    PermissionCard, PermissionPreview, permission_preview, tool_permission_preview,
};
mod plan;
use plan::submitted_plan;
pub use plan::{
    PlanDecision, PlanLine, PlanRevision, PlanSummary, ProposalSource, active_plan_summary,
    plan_difference, plan_revision,
};
mod reply;
mod terminal_report;
pub use terminal_report::{TerminalReport, runnable_command};
mod steps;
pub mod tool_output;
pub use steps::{StepIcon, StepSummary, step_time, thought_title, tool_heading};
mod text_size;
pub use text_size::TextSize;
mod usage;
pub use events::{event_label, event_summary};
pub use files::{ReviewedFile, TurnEdits, reviewed_files};
pub use reply::{reply_text, reply_time, writing_row};
pub(crate) use usage::bound_context;
pub use usage::{
    ContextReading, ContextUsage, composer_context, context_usage, context_usage_percent,
    fullest_limit_for_model, rate_limit_label, rate_limit_reached, reported_limits,
    turn_token_count, warning_limit, warning_limit_for_model,
};

use anyhow::{Context, Result};
use fastvibe_core::{
    ReasoningLevel, Role,
    harness::{RunState, model::*},
    repository::{RecordedChange, RunView, SessionView},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Parse the prose shared by composer and transcript. A single dollar sign can be currency.
pub fn prose_ast(source: &str) -> Option<markdown::mdast::Node> {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.math_text_single_dollar = false;
    markdown::to_mdast(source, &options).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowKind {
    RunStatus,
    Message,
    Tool,
    Task,
    Plan,
    Interaction,
    Diff,
    Activity,
    Git,
    Compaction,
    RateLimit,
    Usage,
    Notice,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimelineEntry {
    pub run_id: Uuid,
    pub kind: RowKind,
    pub index: usize,
}

/// A sidebar session's attention state — the design guide's status-dot triad
/// (`docs/kettu-design-reference.md` §4.1). Waiting outranks running: an
/// agent that needs the user wins the row's only high-salience color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    /// The agent waits on the user (pending interaction, or parked in the
    /// Waiting state across restarts).
    WaitingForYou,
    /// A run is in flight in this app instance, or the persisted state says
    /// the agent is starting/running.
    Running,
    /// The last run failed.
    Failed,
    /// Nothing to do — rows in this state draw no dot at all.
    Idle,
}

/// Projects a session's persisted run state, whether a live run exists for it
/// in this app instance, and whether its active view holds pending
/// interactions into one sidebar status.
pub fn session_status(state: RunState, run_in_flight: bool, has_pending: bool) -> SessionStatus {
    if has_pending || state == RunState::Waiting {
        SessionStatus::WaitingForYou
    } else if run_in_flight || state == RunState::Starting || state == RunState::Running {
        SessionStatus::Running
    } else if state == RunState::Failed {
        SessionStatus::Failed
    } else {
        SessionStatus::Idle
    }
}

pub fn record_order(
    order: &mut Vec<TimelineEntry>,
    snapshot: &SessionView,
    change: &RecordedChange,
) {
    let Some(run) = snapshot.runs.iter().find(|r| r.run_id == change.run_id) else {
        return;
    };
    record_event_order(order, run, &change.event);
}

pub(crate) fn record_event_order(
    order: &mut Vec<TimelineEntry>,
    run: &RunView,
    event: &NormalizedEvent,
) {
    let view = &run.view;
    let scope = &event.scope;
    macro_rules! locate {
        ($kind:ident, $list:ident, $id:expr) => {
            view.$list
                .iter()
                .position(|x| x.scope.same_owner(scope) && x.value.id == *$id)
                .map(|index| (RowKind::$kind, index))
        };
    }
    let key = match &event.change {
        Change::Message(v) => locate!(Message, messages, &v.id),
        Change::TextDelta { id, .. } => locate!(Message, messages, id),
        Change::Tool(v) => locate!(Tool, tools, &v.id),
        Change::Task(v) => locate!(Task, tasks, &v.id),
        Change::Plan(v) => locate!(Plan, plans, &v.id),
        Change::Interaction(v) => locate!(Interaction, interactions, &v.id),
        Change::Diff { id, .. } => locate!(Diff, diffs, id),
        Change::Activity(v) => locate!(Activity, activities, &v.id),
        Change::Git(_) => Some((
            RowKind::Git,
            order
                .iter()
                .filter(|r| r.run_id == run.run_id && r.kind == RowKind::Git)
                .count(),
        )),
        Change::Usage(v) => locate!(Usage, usage, &v.id),
        Change::OutputSpeed(_)
        | Change::PromptCache(_)
        | Change::NoticeText { .. }
        | Change::ToolSummary { .. } => None,
        Change::Notice { .. } => Some((
            RowKind::Notice,
            order
                .iter()
                .filter(|r| r.run_id == run.run_id && r.kind == RowKind::Notice)
                .count(),
        )),
        Change::Compaction(_) => Some((
            RowKind::Compaction,
            order
                .iter()
                .filter(|r| r.run_id == run.run_id && r.kind == RowKind::Compaction)
                .count(),
        )),
        Change::RateLimits(limits) => {
            for limit in limits {
                if let Some((kind, index)) = locate!(RateLimit, rate_limits, &limit.id) {
                    let row = TimelineEntry {
                        run_id: run.run_id,
                        kind,
                        index,
                    };
                    if !order.contains(&row) {
                        order.push(row);
                    }
                }
            }
            None
        }
        Change::FormPageCompleted { .. } => None,
        Change::TurnEnd(_)
        | Change::State { .. }
        | Change::Settled { .. }
        | Change::Configuration { .. } => Some((RowKind::RunStatus, 0)),
        Change::InteractionReply { id, .. } | Change::InteractionResolved { id, .. } => {
            locate!(Interaction, interactions, id)
        }
        Change::Session { .. } => Some((RowKind::RunStatus, 0)),
    };
    if let Some((kind, index)) = key {
        let row = TimelineEntry {
            run_id: run.run_id,
            kind,
            index,
        };
        if !order.contains(&row) {
            order.push(row);
        }
    }
}

pub fn validate_response(request: &Interaction, response: &InteractionResponse) -> Result<()> {
    request.validate_response(response)
}

/// Text fields retain exact strings; other field types use JSON literals. The
/// nested schema is validated by the same core validator as the driver.
pub fn form_response(
    fields: &[FormField],
    values: &BTreeMap<String, String>,
) -> Result<InteractionResponse> {
    let mut result = BTreeMap::new();
    for field in fields {
        let text = values.get(&field.id).map(String::as_str).unwrap_or("");
        if text.is_empty() && !field.required {
            continue;
        }
        let value = parse_form_value(field, text)?;
        result.insert(field.id.clone(), value);
    }
    Ok(InteractionResponse::Form(result))
}

pub fn parse_form_value(field: &FormField, text: &str) -> Result<Value> {
    if field.kind == FieldKind::String {
        return Ok(Value::String(text.into()));
    }
    serde_json::from_str(text).with_context(|| format!("{}的格式无效", field.label()))
}

/// The wall clock in milliseconds, the one place elapsed-time labels and run
/// start stamps read it from.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub fn reasoning(value: &str) -> Option<ReasoningLevel> {
    Some(match value {
        "default" => ReasoningLevel::Default,
        "minimal" => ReasoningLevel::Minimal,
        "low" => ReasoningLevel::Low,
        "medium" => ReasoningLevel::Medium,
        "high" => ReasoningLevel::High,
        "xhigh" => ReasoningLevel::Xhigh,
        "max" => ReasoningLevel::Max,
        "ultra" => ReasoningLevel::Ultra,
        "none" => ReasoningLevel::None,
        _ => return None,
    })
}
pub fn reasoning_label(value: ReasoningLevel) -> &'static str {
    match value {
        ReasoningLevel::Default => "默认",
        ReasoningLevel::Minimal => "minimal",
        ReasoningLevel::Low => "low",
        ReasoningLevel::Medium => "medium",
        ReasoningLevel::High => "high",
        ReasoningLevel::Xhigh => "xhigh",
        ReasoningLevel::Max => "max",
        ReasoningLevel::Ultra => "ultra",
        ReasoningLevel::None => "none",
    }
}
/// Only deliberate web navigation. Tool output cannot launch local applications
/// via file:, javascript:, shell handlers or embedded credentials.
pub fn web_url(value: &str) -> Option<String> {
    fastvibe_core::harness::form_web_url(value)
}

/// Markdown images are shown as links until explicitly opened. Do not let a
/// transcript silently fetch remote pixels or arbitrary local files.
pub fn safe_markdown(text: &str) -> String {
    sanitized_markdown(text, false)
}

/// In a session the native picture renderer handles image destinations explicitly named in prose.
pub fn reply_markdown(text: &str) -> String {
    streaming_reply_markdown(text, false)
}
pub fn streaming_reply_markdown(text: &str, live: bool) -> String {
    sanitized_markdown(
        &pictures::spaced_images(&file_refs::citations(text, live)),
        true,
    )
}
fn sanitized_markdown(text: &str, pictures: bool) -> String {
    use pulldown_cmark::{Event, Parser, Tag};
    let mut replacements = Vec::new();
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                if pictures && pictures::Picture::is_markdown_image(&dest_url) {
                    continue;
                }
                let replacement = if let Some(url) = web_url(&dest_url) {
                    format!("[图片]({url})")
                } else {
                    "图片附件（此链接无法直接打开）".to_owned()
                };
                replacements.push((range, replacement));
            }
            Event::Html(html) | Event::InlineHtml(html) => replacements.push((
                range,
                html.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;"),
            )),
            _ => {}
        }
    }
    replacements.sort_by_key(|(range, _)| range.start);
    let mut result = String::new();
    let mut cursor = 0;
    for (range, replacement) in replacements {
        if range.start < cursor {
            continue;
        }
        result.push_str(&text[cursor..range.start]);
        result.push_str(&replacement);
        cursor = range.end;
    }
    result.push_str(&text[cursor..]);
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

/// Parses numbered rows for a patch whose file is already identified by its card.
pub fn parse_unified_diff(diff: &str) -> Vec<DiffLine> {
    diff_rows(diff, false)
}

/// A turn-level patch can contain several files. Preserve its file boundaries
/// in the stream unless the caller supplies a file name for the whole card.
pub fn diff_rows(diff: &str, show_paths: bool) -> Vec<DiffLine> {
    let mut rows = Vec::new();
    visit_diff(diff, show_paths, |kind, text, old_line, new_line| {
        rows.push(DiffLine {
            kind,
            text: text.to_owned(),
            old_line,
            new_line,
        })
    });
    rows
}

fn visit_diff(
    diff: &str,
    show_paths: bool,
    mut visit: impl FnMut(DiffLineKind, &str, Option<u32>, Option<u32>),
) {
    let (mut old_ln, mut new_ln) = (1_u32, 1_u32);
    let (mut old_remaining, mut new_remaining) = (0_u32, 0_u32);
    let mut git_header = false;

    for raw in diff.lines() {
        let in_hunk = old_remaining > 0 || new_remaining > 0;
        let (kind, text, left, right) = if let Some(files) = raw.strip_prefix("diff --git ") {
            git_header = true;
            old_remaining = 0;
            new_remaining = 0;
            if !show_paths {
                continue;
            }
            (DiffLineKind::Hunk, files, None, None)
        } else if !in_hunk && (raw.starts_with("--- ") || raw.starts_with("+++ ")) {
            if !show_paths || git_header {
                continue;
            }
            (DiffLineKind::Hunk, raw, None, None)
        } else if raw.starts_with("index ")
            || raw.starts_with("new file mode")
            || raw.starts_with("deleted file mode")
            || raw.starts_with("\\ No newline")
        {
            continue;
        } else if raw.starts_with("@@") {
            if let Some([(old_start, old_count), (new_start, new_count)]) = hunk_ranges(raw) {
                old_ln = old_start;
                new_ln = new_start;
                old_remaining = old_count;
                new_remaining = new_count;
            }
            (DiffLineKind::Hunk, raw, None, None)
        } else if let Some(text) = raw.strip_prefix('+') {
            let number = new_ln;
            new_ln = new_ln.saturating_add(1);
            new_remaining = new_remaining.saturating_sub(1);
            (DiffLineKind::Added, text, None, Some(number))
        } else if let Some(text) = raw.strip_prefix('-') {
            let number = old_ln;
            old_ln = old_ln.saturating_add(1);
            old_remaining = old_remaining.saturating_sub(1);
            (DiffLineKind::Removed, text, Some(number), None)
        } else {
            let numbers = (Some(old_ln), Some(new_ln));
            old_ln = old_ln.saturating_add(1);
            new_ln = new_ln.saturating_add(1);
            old_remaining = old_remaining.saturating_sub(1);
            new_remaining = new_remaining.saturating_sub(1);
            (
                DiffLineKind::Context,
                raw.strip_prefix(' ').unwrap_or(raw),
                numbers.0,
                numbers.1,
            )
        };
        visit(kind, text, left, right);
    }
}

fn hunk_ranges(header: &str) -> Option<[(u32, u32); 2]> {
    let inner = header.strip_prefix("@@")?.split("@@").next()?.trim();
    let mut fields = inner.split_whitespace();
    let range = |field: &str| -> Option<(u32, u32)> {
        let (start, count) = field.split_once(',').unwrap_or((field, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some([
        range(fields.next()?.strip_prefix('-')?)?,
        range(fields.next()?.strip_prefix('+')?)?,
    ])
}

pub fn diff_stats(lines: &[DiffLine]) -> (usize, usize) {
    let added = lines
        .iter()
        .filter(|l| l.kind == DiffLineKind::Added)
        .count();
    let removed = lines
        .iter()
        .filter(|l| l.kind == DiffLineKind::Removed)
        .count();
    (added, removed)
}

/// Count the same edits the corresponding patch displays. A lone snapshot of
/// an existing file describes its contents, but cannot establish a line count.
pub fn file_change_counts(file: &FileChange) -> Option<(usize, usize)> {
    if let Some(patch) = file.diff.as_deref().filter(|p| !p.is_empty()) {
        if patch
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch")
        {
            return None;
        }
        let (mut add, mut del) = (0, 0);
        visit_diff(patch, false, |kind, _, _, _| match kind {
            DiffLineKind::Added => add += 1,
            DiffLineKind::Removed => del += 1,
            _ => {}
        });
        return Some((add, del));
    }
    match (&file.before, &file.after) {
        (Some(before), Some(after)) => {
            let diff = similar::TextDiff::from_lines(before, after);
            Some(
                diff.ops()
                    .iter()
                    .filter(|op| op.tag() != similar::DiffTag::Equal)
                    .fold((0, 0), |(a, d), op| {
                        (a + op.new_range().len(), d + op.old_range().len())
                    }),
            )
        }
        (None, Some(after)) if file.kind == FileChangeKind::Add => Some((after.lines().count(), 0)),
        (Some(before), None) if file.kind == FileChangeKind::Delete => {
            Some((0, before.lines().count()))
        }
        _ => None,
    }
}

/// Generate the same unified hunks for edit approvals, tool results and turn reviews.
pub fn synthesize_edit_diff(before: &str, after: &str) -> String {
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .to_string()
}

/// Collects all file changes reported across a session's diffs and tool runs,
/// preserving chronological order.
pub fn session_file_changes(view: &SessionView) -> Vec<FileChange> {
    view.runs
        .iter()
        .flat_map(|run| reviewed_files(&run.view))
        .flat_map(|file| file.changes)
        .collect()
}

/// Splits a trailing `(Recommended)` or `(推荐)` badge from an option label so
/// it can render in muted metadata styling.
pub fn split_recommended_tag(label: &str) -> (&str, Option<&str>) {
    let trimmed = label.trim();
    for suffix in ["(Recommended)", "(recommended)", "(推荐)", "（推荐）"] {
        if let Some(head) = trimmed.strip_suffix(suffix) {
            let tag = suffix
                .trim_start_matches(['(', '（'])
                .trim_end_matches([')', '）']);
            return (head.trim_end(), Some(tag));
        }
    }
    (trimmed, None)
}

/// Infers a refined tool category when a provider emits `ToolKind::Other`
/// for common read/search/edit tool names.
pub fn effective_tool_kind(tool: &ToolView) -> ToolKind {
    if matches!(tool.kind, ToolKind::Search | ToolKind::Other)
        && (matches!(tool.name.as_str(), "WebFetch" | "web_fetch") || tool.page_url().is_some())
    {
        return ToolKind::Fetch;
    }
    if tool.kind != ToolKind::Other {
        return tool.kind.clone();
    }
    let name = tool.name.to_ascii_lowercase();
    if name == "read" {
        ToolKind::Read
    } else if name == "ls" || name == "list_files" {
        ToolKind::ListFiles
    } else if name.starts_with("mcp__") {
        ToolKind::Mcp
    } else if name.contains("bash")
        || name.contains("command")
        || name.contains("exec")
        || name == "terminal"
    {
        ToolKind::Command
    } else if name.contains("edit") || name.contains("write") || name.contains("patch") {
        ToolKind::FileChange
    } else if name.contains("grep")
        || name.contains("glob")
        || name.contains("search")
        || name.contains("find")
        || name.contains("fetch")
    {
        ToolKind::Search
    } else if name.contains("agent") || name.contains("task") {
        ToolKind::Agent
    } else if name.contains("image") {
        ToolKind::Image
    } else {
        ToolKind::Other
    }
}

/// Some adapters namespace the name, while others report the same server separately.
fn mcp_target(name: &str, server: Option<&str>) -> String {
    let name = name.trim();
    let qualified = name.strip_prefix("mcp__").and_then(|s| s.split_once("__"));
    let (server, name) = match qualified {
        Some((prefix, short)) if !prefix.is_empty() && !short.is_empty() => {
            (server.or(Some(prefix)), short)
        }
        _ => (server, name),
    };
    match (server.filter(|s| !s.is_empty()), name) {
        (Some(s), "" | "mcpToolCall") => s.to_owned(),
        (Some(s), name) => format!("{s}/{name}"),
        (None, "mcpToolCall") => String::new(),
        (None, name) => name.to_owned(),
    }
}

/// Concise label for a collapsed tool row, including its target when supplied.
pub fn tool_summary(tool: &ToolView) -> String {
    match tool.name.as_str() {
        "EnterPlanMode" => return "开始规划".into(),
        "ExitPlanMode" => return "提交计划".into(),
        _ => {}
    }
    let field = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| tool.input.as_ref()?.get(name)?.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let kind = effective_tool_kind(tool);
    let verb = match kind {
        ToolKind::Command => "执行命令",
        ToolKind::Read => "读取文件",
        ToolKind::ListFiles => "列出文件",
        ToolKind::FileChange => "修改文件",
        ToolKind::Search => "搜索",
        ToolKind::Fetch => "读取网页",
        ToolKind::Mcp => {
            if let Some(title) = tool
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty() && *t != tool.name && !t.starts_with("mcp__"))
            {
                return title.to_owned();
            }
            let target = mcp_target(&tool.name, tool.server.as_deref());
            return if target.is_empty() {
                "调用工具".into()
            } else {
                format!("调用工具 · {target}")
            };
        }
        ToolKind::Agent => match tool.name.as_str() {
            "wait" | "waitAgent" | "wait_agent" => "等待任务",
            "sendInput" | "send_input" => "补充任务说明",
            "resumeAgent" | "resume_agent" => "继续任务",
            "closeAgent" | "close_agent" => "结束任务",
            _ => "委派任务",
        },
        ToolKind::Image => "处理图片",
        ToolKind::Other => "工具调用",
    };
    if let Some(url) = tool.page_url() {
        return format!("{verb} · {url}");
    }
    if !matches!(
        kind,
        ToolKind::Read | ToolKind::ListFiles | ToolKind::Search
    ) && let Some(cmd) = tool
        .command
        .as_deref()
        .or_else(|| field(&["command", "cmd"]))
    {
        return format!("执行命令 · {cmd}");
    }
    if let Some(file) = tool.files.first() {
        return if tool.files.len() == 1 {
            format!("{verb} · {}", file.path)
        } else {
            format!("{verb} · {} 等 {} 个文件", file.path, tool.files.len())
        };
    }
    if let Some(target) = field(&[
        "pattern",
        "query",
        "file_path",
        "path",
        "url",
        "description",
        "subject",
    ])
    .or_else(|| {
        let input = tool.input.as_ref()?;
        (tool.name == "webSearch")
            .then(|| input["action"]["query"].as_str())?
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }) {
        return format!("{verb} · {target}");
    }
    if let Some(title) = tool
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != tool.name)
    {
        return title.into();
    }
    if let Some(server) = &tool.server {
        return format!("{verb} · {server}/{}", tool.name);
    }
    if kind == ToolKind::Other && !tool.name.is_empty() && verb == "工具调用" {
        return tool.name.clone();
    }
    verb.into()
}

/// Built-in tools sometimes carry the entire wire item as their "input".
/// Keep actual arguments on the card and leave the envelope in event history.
pub fn tool_input_preview(tool: &ToolView) -> Option<String> {
    let Some(input) = tool.input.as_ref() else {
        return tool.input_text.clone();
    };
    if !tool.files.is_empty() && tool.kind == ToolKind::FileChange && input.is_array() {
        return None;
    }
    let pretty = |value: &Value| serde_json::to_string_pretty(value).ok();
    if input.get("id").and_then(Value::as_str) != Some(tool.id.as_str()) {
        return pretty(input);
    }
    match input.get("type").and_then(Value::as_str) {
        Some("webSearch")
            if matches!(
                input["action"]["type"].as_str(),
                Some("openPage" | "findInPage" | "search")
            ) =>
        {
            let action = &input["action"];
            let args: serde_json::Map<_, _> = ["url", "pattern", "query", "queries"]
                .into_iter()
                .filter_map(|key| {
                    let value = action
                        .get(key)
                        .filter(|v| !v.is_null())
                        .or_else(|| input.get(key).filter(|v| !v.is_null()))?;
                    Some((key.to_owned(), value.clone()))
                })
                .collect();
            (!args.is_empty())
                .then(|| pretty(&Value::Object(args)))
                .flatten()
        }
        Some("imageGeneration" | "imageView" | "webSearch" | "sleep") => {
            let args: serde_json::Map<_, _> =
                ["query", "action", "path", "prompt", "size", "durationMs"]
                    .into_iter()
                    .filter_map(|key| Some((key.to_owned(), input.get(key)?.clone())))
                    .collect();
            (!args.is_empty())
                .then(|| pretty(&Value::Object(args)))
                .flatten()
        }
        _ => pretty(input),
    }
}

/// A provider may put its internal agent path or a thread UUID in the
/// nominal title. User-authored task descriptions are more informative.
pub fn task_display_name(task: &TaskView) -> Option<&str> {
    task.title
        .as_deref()
        .map(str::trim)
        .filter(|t| readable_task_label(task, t) && !agent_path(t))
        .or_else(|| task_description(task))
}

pub fn task_description(task: &TaskView) -> Option<&str> {
    task.description
        .as_deref()
        .map(str::trim)
        .filter(|s| readable_task_label(task, s))
}

/// Some adapters repeat the description, result and duration on every progress notification.
pub fn task_progress(task: &TaskView) -> Option<Progress> {
    let mut progress = task.progress.clone()?;
    progress.message = progress.message.filter(|s| {
        let text = s.trim();
        readable_task_label(task, text)
            && ![task.description.as_deref(), task.summary.as_deref()]
                .into_iter()
                .flatten()
                .any(|field| field.trim() == text)
    });
    if progress.elapsed_ms == task.duration_ms {
        progress.elapsed_ms = None;
    }
    (progress.message.is_some()
        || progress.current.is_some()
        || progress.total.is_some()
        || progress.elapsed_ms.is_some())
    .then_some(progress)
}

fn readable_task_label(task: &TaskView, s: &str) -> bool {
    !s.is_empty()
        && s != task.id
        && task.agent_id.as_deref() != Some(s)
        && !(task.agent_id.is_some() && agent_path(s))
        && Uuid::parse_str(s).is_err()
}

fn agent_path(s: &str) -> bool {
    s == "/root" || s.starts_with("/root/") && !s.contains(char::is_whitespace)
}

fn delegated_task_represents_tool(view: &ViewState, entry: &Scoped<ToolView>) -> bool {
    let tool = &entry.value;
    if effective_tool_kind(tool) != ToolKind::Agent
        || tool.status == fastvibe_core::harness::ToolStatus::Failed
        || tool.error.is_some()
        || tool.combined_output.is_some()
        || tool.stdout.is_some()
        || tool.stderr.is_some()
        || !tool.files.is_empty()
        || tool.progress.is_some()
    {
        return false;
    }
    let related: Vec<_> = view
        .tasks
        .iter()
        .filter(|task| {
            task.scope.same_owner(&entry.scope)
                && task.value.tool_id.as_deref() == Some(tool.id.as_str())
                && task.value.state != TaskState::Deleted
        })
        .collect();
    !related.is_empty()
        && tool.output.iter().all(|b| {
            matches!(b, ContentBlock::Text { text, .. } if
        text.is_empty() || related.iter().any(|t| t.value.summary.as_deref() == Some(text)))
        })
}

/// Address in the immutable ordered block list of a projected message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessagePart {
    pub message: usize,
    pub block: usize,
}

impl MessagePart {
    fn joins_row(self, next: Self, view: &ViewState) -> bool {
        self.message == next.message
            || (view.messages[next.message].value.role == Role::Assistant
                && self.shares_message(&next, view))
    }

    /// A native message can be delivered as several normalized entries.
    /// Identical native IDs in a different conversation still denote different messages.
    pub fn shares_message(&self, other: &Self, view: &ViewState) -> bool {
        if self.message == other.message {
            return true;
        }
        let a = &view.messages[self.message];
        let b = &view.messages[other.message];
        a.scope.message_id.is_some()
            && a.scope.message_id == b.scope.message_id
            && a.scope.same_owner(&b.scope)
            && a.value.role == b.value.role
    }
}

/// Render consecutive assistant text as one Markdown document. Providers
/// can split a single paragraph or code fence across message boundaries.
pub fn display_message_blocks(view: &ViewState, parts: &[MessagePart]) -> Vec<ContentBlock> {
    let mut blocks = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let message = &view.messages[part.message].value;
        let block = &message.blocks[part.block];
        if message.role == Role::Assistant
            && let ContentBlock::Text { text, citations } = block
            && citations.is_empty()
            && let Some(ContentBlock::Text {
                text: previous,
                citations,
            }) = blocks.last_mut()
            && citations.is_empty()
        {
            if !part.shares_message(&parts[index - 1], view)
                && !previous.ends_with(char::is_whitespace)
                && !text.starts_with(char::is_whitespace)
            {
                previous.push_str("\n\n");
            }
            previous.push_str(text);
        } else {
            blocks.push(block.clone());
        }
    }
    blocks
}

/// One execution step collapsed inside a `DisplayRow::StepGroup` so provider
/// differences (Codex split reasoning vs. Claude thinking/tool streams) render
/// in a single native step disclosure bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepItem {
    ForwardedPrompt {
        run_id: Uuid,
        part: MessagePart,
    },
    Thinking {
        run_id: Uuid,
        message_index: usize,
        block_index: usize,
    },
    ToolOutput {
        run_id: Uuid,
        index: usize,
    },
    Tool {
        run_id: Uuid,
        index: usize,
    },
    Task {
        run_id: Uuid,
        index: usize,
    },
    Activity {
        run_id: Uuid,
        index: usize,
    },
}

impl StepItem {
    pub fn run_id(&self) -> Uuid {
        match self {
            Self::ForwardedPrompt { run_id, .. }
            | Self::Thinking { run_id, .. }
            | Self::ToolOutput { run_id, .. }
            | Self::Tool { run_id, .. }
            | Self::Task { run_id, .. }
            | Self::Activity { run_id, .. } => *run_id,
        }
    }
}

/// Presentation-level row displayed in the transcript `MessageScroller`.
/// Filters out telemetry/duplicate rows and merges consecutive reasoning/tool
/// activity into one `StepGroup`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayRow {
    Message {
        run_id: Uuid,
        parts: Vec<MessagePart>,
    },
    StepGroup {
        run_id: Uuid,
        items: Vec<StepItem>,
    },
    Plan {
        run_id: Uuid,
        source: ProposalSource,
    },
    Interaction {
        run_id: Uuid,
        index: usize,
        tool: Option<usize>,
    },
    FileChanges {
        run_id: Uuid,
    },
    Git {
        run_id: Uuid,
        index: usize,
    },
    Compaction {
        run_id: Uuid,
        index: usize,
    },
    RateLimitWarning {
        run_id: Uuid,
        index: usize,
    },
    Notice {
        run_id: Uuid,
        index: usize,
    },
    Error {
        run_id: Uuid,
    },
    Stopped {
        run_id: Uuid,
    },
    LiveTurn {
        run_id: Uuid,
    },
}

/// Keyboard decisions and the pending-request jump follow the visible transcript order.
pub fn first_waiting_row<'a>(
    rows: &[DisplayRow],
    view: &'a SessionView,
) -> Option<(usize, Uuid, &'a Interaction)> {
    rows.iter().enumerate().find_map(|(row, entry)| {
        let DisplayRow::Interaction { run_id, index, .. } = entry else {
            return None;
        };
        let run = view.runs.iter().find(|r| r.run_id == *run_id)?;
        let request = &run.view.interactions.get(*index)?.value;
        request.waits_for_user().then_some((row, *run_id, request))
    })
}

pub fn waiting_label(request: Option<&Interaction>) -> &'static str {
    match request.map(|r| &r.body) {
        Some(InteractionBody::Permission { .. }) => "等待你的授权",
        Some(InteractionBody::Questions(_)) => "等待你的回答",
        Some(InteractionBody::Form { .. }) => "等待你填写表单",
        Some(InteractionBody::Dialog { .. }) => "等待你确认",
        Some(InteractionBody::Service { .. }) | None => "等待处理",
    }
}

/// Empty lifecycle hooks routinely surround even a one-word answer. The
/// journal retains them all. Only progress, output or an abnormal outcome
/// belongs in the conversation's execution steps.
fn show_activity(activity: &Activity) -> bool {
    activity.kind != "hook"
        || matches!(
            activity.state,
            TaskState::Failed
                | TaskState::Stopped
                | TaskState::Interrupted
                | TaskState::Blocked
                | TaskState::Paused
        )
        || activity
            .detail
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        || activity.progress.as_ref().is_some_and(|p| {
            p.current.is_some()
                || p.total.is_some()
                || p.message.as_deref().is_some_and(|s| !s.trim().is_empty())
        })
}
pub fn activity_name(activity: &Activity) -> &str {
    if activity.kind == "hook" {
        match activity.title.as_str() {
            "sessionStart" | "SessionStart" => "会话启动检查",
            "userPromptSubmit" | "UserPromptSubmit" => "发送前检查",
            "stop" | "Stop" => "结束检查",
            "" | "Hook" | "hook" => "执行检查",
            name => name,
        }
    } else if activity.title.is_empty() {
        "执行进度"
    } else {
        &activity.title
    }
}
fn is_redundant_todo_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "todowrite" | "todo_write" | "taskcreate" | "taskupdate" | "tasklist" | "taskget"
    )
}

impl DisplayRow {
    pub fn message<'v>(&self, view: &'v ViewState) -> Option<&'v MessageView> {
        let Self::Message { parts, .. } = self else {
            return None;
        };
        Some(&view.messages.get(parts.first()?.message)?.value)
    }

    pub fn is_turn_prompt(&self, view: &ViewState) -> bool {
        self.message(view).is_some_and(|message| {
            message.role == Role::User && !message.id.starts_with("fastvibe-steer:")
        })
    }

    pub fn run_id(&self) -> Uuid {
        match self {
            Self::Message { run_id, .. }
            | Self::StepGroup { run_id, .. }
            | Self::Plan { run_id, .. }
            | Self::Interaction { run_id, .. }
            | Self::FileChanges { run_id }
            | Self::Git { run_id, .. }
            | Self::Compaction { run_id, .. }
            | Self::Notice { run_id, .. }
            | Self::RateLimitWarning { run_id, .. }
            | Self::Error { run_id }
            | Self::Stopped { run_id }
            | Self::LiveTurn { run_id } => *run_id,
        }
    }
}

fn push_prose(rows: &mut Vec<DisplayRow>, run_id: Uuid, part: MessagePart, view: &ViewState) {
    if let Some(DisplayRow::Message {
        run_id: previous,
        parts,
    }) = rows.last_mut()
        && *previous == run_id
        && let Some(last) = parts.last()
        && last.joins_row(part, view)
    {
        parts.push(part);
    } else {
        rows.push(DisplayRow::Message {
            run_id,
            parts: vec![part],
        });
    }
}

fn push_step(out: &mut Vec<DisplayRow>, step: StepItem) {
    let target_run = step.run_id();
    if let Some(DisplayRow::StepGroup { run_id, items }) = out.last_mut()
        && *run_id == target_run
    {
        if !items.contains(&step) {
            items.push(step);
        }
        return;
    }
    out.push(DisplayRow::StepGroup {
        run_id: target_run,
        items: vec![step],
    });
}

/// An adapter can send indentation or a newline as its own content block.
/// Decide whether it belongs to visible prose once the native message is assembled.
fn remove_blank_rows(rows: &mut Vec<DisplayRow>, view: &ViewState) {
    let count = rows.len();
    rows.retain(|row| match row {
        DisplayRow::Message { parts, .. } => parts.iter().any(|part| {
            !matches!(&view.messages[part.message].value.blocks[part.block],
                ContentBlock::Text { text, .. } if text.trim().is_empty())
        }),
        _ => true,
    });
    if rows.len() == count {
        return;
    }
    // A discarded placeholder can sit between two runs of steps or pieces of one reply.
    rows.dedup_by(|later, earlier| match (earlier, later) {
        (DisplayRow::StepGroup { items, .. }, DisplayRow::StepGroup { items: more, .. }) => {
            items.append(more);
            true
        }
        (DisplayRow::Message { parts, .. }, DisplayRow::Message { parts: more, .. })
            if parts
                .last()
                .is_some_and(|last| last.joins_row(more[0], view)) =>
        {
            parts.append(more);
            true
        }
        _ => false,
    });
}

/// Converts raw core `TimelineEntry` rows and `SessionView` state into a clean,
/// provider-agnostic stream of `DisplayRow`s.
pub fn project_display_rows(
    timeline: &[TimelineEntry],
    view: Option<&SessionView>,
) -> Vec<DisplayRow> {
    view.map_or_else(Vec::new, |view| project_display_turns(timeline, &view.runs))
}

pub(crate) fn project_display_turns(
    timeline: &[TimelineEntry],
    runs: &[RunView],
) -> Vec<DisplayRow> {
    let mut entries: BTreeMap<_, Vec<_>> = runs.iter().map(|r| (r.run_id, vec![])).collect();
    for entry in timeline {
        if let Some(group) = entries.get_mut(&entry.run_id) {
            group.push(entry);
        }
    }
    let mut rows = Vec::new();
    for run in runs {
        let events = entries.remove(&run.run_id).unwrap_or_default();
        rows.extend(project_turn(run, events));
    }
    rows
}

fn project_turn(run: &RunView, events: Vec<&TimelineEntry>) -> Vec<DisplayRow> {
    let mut out = Vec::with_capacity(events.len());
    let mut whitespace_fragments = false;
    let mut seen = BTreeSet::new();
    let mut paired_compactions = BTreeSet::new();
    let rv = &run.view;
    let ending = ending::ending(run);
    let legacy_limit_notice = match rv.end_reason() {
        Some(fastvibe_core::harness::ending::TurnEndReason::OutputLimit) => {
            Some("本次回复已达到输出长度上限，可发送消息继续。")
        }
        Some(fastvibe_core::harness::ending::TurnEndReason::ContextLimit) => {
            Some("上下文已达到模型容量上限，本次回复提前结束。")
        }
        _ => None,
    };
    let mut shown_followups = BTreeSet::new();
    let question_items: std::collections::HashMap<_, _> = rv
        .interactions
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(&item.value.body, InteractionBody::Questions(_)))
        .filter_map(|(i, q)| {
            q.value.followup.as_ref().map(|target| {
                (
                    (target.binding.remote_id.as_str(), target.item_id.as_str()),
                    i,
                )
            })
        })
        .collect();
    let has_plan = |scope: &Scope| {
        rv.plans
            .iter()
            .any(|plan| plan.scope.same_owner(scope) && plan.value.is_checklist(&plan.scope))
    };

    let (approval_tools, owned_tools) = permission::approved_tools(&events, rv);
    for entry in events {
        if !seen.insert((entry.run_id, entry.kind, entry.index)) {
            continue;
        }
        match entry.kind {
            RowKind::Usage => {}
            RowKind::RunStatus => {}
            RowKind::RateLimit => {
                if let Some(limit) = rv.rate_limits.get(entry.index).map(|s| &s.value) {
                    let high_usage = limit.used_percent.is_some_and(|p| p >= 80.0);
                    let throttled = limit.status.as_deref().is_some_and(|s| {
                        let trimmed = s.trim();
                        !trimmed.is_empty()
                            && !trimmed.eq_ignore_ascii_case("ok")
                            && !trimmed.eq_ignore_ascii_case("allowed")
                    });
                    if high_usage || throttled {
                        out.push(DisplayRow::RateLimitWarning {
                            run_id: entry.run_id,
                            index: entry.index,
                        });
                    }
                }
            }
            RowKind::Message => {
                let Some(message) = rv.messages.get(entry.index) else {
                    continue;
                };
                let msg = &message.value;
                if msg.role == Role::Assistant
                    && message.scope.is_root(rv.remote_session_id.as_deref())
                    && let Some(owner) = message.scope.session_id.as_deref()
                    && let Some(&index) = question_items.get(&(owner, msg.id.as_str()))
                {
                    if shown_followups.insert(index) {
                        out.push(DisplayRow::Interaction {
                            run_id: entry.run_id,
                            index,
                            tool: None,
                        });
                    }
                    continue;
                }
                let forwarded = msg.role == Role::User
                    && !message.scope.is_root(rv.remote_session_id.as_deref());
                if msg.role == Role::Tool {
                    if msg.blocks.iter().any(|block|!matches!(block,ContentBlock::Text{text,..} if text.trim().is_empty())){
                        push_step(&mut out,StepItem::ToolOutput{run_id:entry.run_id,index:entry.index});
                    }
                    continue;
                }
                for (block_index, block) in msg.blocks.iter().enumerate() {
                    let part = MessagePart {
                        message: entry.index,
                        block: block_index,
                    };
                    match block {
                        ContentBlock::Thinking { text, .. } if text.trim().is_empty() => {}
                        ContentBlock::Thinking { .. } | ContentBlock::RedactedThinking { .. } => {
                            push_step(
                                &mut out,
                                StepItem::Thinking {
                                    run_id: entry.run_id,
                                    message_index: entry.index,
                                    block_index,
                                },
                            )
                        }
                        ContentBlock::Text { text, .. } if text.trim().is_empty() => {
                            if msg.role == Role::Assistant && !text.is_empty() {
                                whitespace_fragments = true;
                                push_prose(&mut out, entry.run_id, part, rv);
                            }
                        }
                        _ if forwarded => push_step(
                            &mut out,
                            StepItem::ForwardedPrompt {
                                run_id: entry.run_id,
                                part,
                            },
                        ),
                        _ => push_prose(&mut out, entry.run_id, part, rv),
                    }
                }
            }
            RowKind::Tool => {
                if owned_tools.contains(&entry.index) {
                    continue;
                }
                let Some(tool) = rv.tools.get(entry.index) else {
                    continue;
                };
                if let Some(text) =
                    submitted_plan(Some(&tool.value.name), tool.value.input.as_ref())
                {
                    if plan::approval_presents(rv, tool, text) {
                        continue;
                    }
                    if plan::is_proposal_tool(&tool.value) {
                        out.push(DisplayRow::Plan {
                            run_id: entry.run_id,
                            source: ProposalSource::Tool(entry.index),
                        });
                        continue;
                    }
                }
                if (has_plan(&tool.scope)
                    && is_redundant_todo_tool(&tool.value.name)
                    && tool.value.error.is_none()
                    && tool.value.status != fastvibe_core::harness::ToolStatus::Failed)
                    || delegated_task_represents_tool(rv, tool)
                {
                    continue;
                }
                push_step(
                    &mut out,
                    StepItem::Tool {
                        run_id: entry.run_id,
                        index: entry.index,
                    },
                );
            }
            RowKind::Task => {
                let Some(task) = rv.tasks.get(entry.index) else {
                    continue;
                };
                if task.value.state == TaskState::Deleted
                    || (has_plan(&task.scope) && task.value.kind.as_deref() == Some("todo"))
                {
                    continue;
                }
                push_step(
                    &mut out,
                    StepItem::Task {
                        run_id: entry.run_id,
                        index: entry.index,
                    },
                );
            }
            RowKind::Activity => {
                if rv
                    .activities
                    .get(entry.index)
                    .is_some_and(|a| show_activity(&a.value))
                {
                    push_step(
                        &mut out,
                        StepItem::Activity {
                            run_id: entry.run_id,
                            index: entry.index,
                        },
                    );
                }
            }
            RowKind::Git => {
                if rv.git_events.get(entry.index).is_some() {
                    out.push(DisplayRow::Git {
                        run_id: entry.run_id,
                        index: entry.index,
                    });
                }
            }
            RowKind::Plan => {
                let Some(scoped) = rv.plans.get(entry.index) else {
                    continue;
                };
                let plan = &scoped.value;
                let non_empty = !plan.text.trim().is_empty()
                    || !plan.is_checklist(&scoped.scope)
                        && plan
                            .explanation
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty());
                if !non_empty {
                    continue;
                }
                if !plan.is_checklist(&scoped.scope)
                    && let Some((index, _)) =
                        rv.interactions.iter().enumerate().find(|(_, review)| {
                            review.value.is_detached_plan_review()
                                && review.scope.same_owner(&scoped.scope)
                                && review.scope.turn_id == scoped.scope.turn_id
                                && review
                                    .value
                                    .followup
                                    .as_ref()
                                    .is_some_and(|target| target.item_id == plan.id)
                        })
                {
                    if shown_followups.insert(index) {
                        out.push(DisplayRow::Interaction {
                            run_id: entry.run_id,
                            index,
                            tool: None,
                        });
                    }
                    continue;
                }
                out.push(DisplayRow::Plan {
                    run_id: entry.run_id,
                    source: ProposalSource::Plan(entry.index),
                });
            }
            // The workbench follows live changes. A finished turn gets one
            // review card below its answer, including tool-only edits.
            RowKind::Diff => {}
            RowKind::Interaction => {
                if rv.interactions.get(entry.index).is_some_and(|q| {
                    q.value.followup.is_none() || shown_followups.insert(entry.index)
                }) {
                    out.push(DisplayRow::Interaction {
                        run_id: entry.run_id,
                        index: entry.index,
                        tool: approval_tools.get(&entry.index).copied(),
                    });
                }
            }
            RowKind::Compaction => {
                let Some(current) = rv.compactions.get(entry.index) else {
                    continue;
                };
                // A start and its outcome occupy one position even if another message
                // arrives between them. Each owner's simultaneous operations keep their own row.
                if let Some(DisplayRow::Compaction { index, .. }) =
                    out.iter_mut().rev().find(|row| {
                        let DisplayRow::Compaction { run_id, index } = row else {
                            return false;
                        };
                        if *run_id != entry.run_id {
                            return false;
                        }
                        let previous = &rv.compactions[*index];
                        previous.value.state == TaskState::Running
                            && previous.scope.same_owner(&current.scope)
                            && previous.scope.turn_id == current.scope.turn_id
                            && previous
                                .scope
                                .item_id
                                .as_ref()
                                .zip(current.scope.item_id.as_ref())
                                .is_none_or(|(a, b)| a == b)
                    })
                {
                    *index = entry.index;
                    continue;
                }
                // Some servers acknowledge the same compaction as both an
                // item completion and a thread notification. Keep its summary.
                if let Some(DisplayRow::Compaction { run_id, index }) = out.last_mut()
                    && *run_id == entry.run_id
                    && !paired_compactions.contains(&(*run_id, *index))
                    && let previous = &rv.compactions[*index]
                    && previous.scope.same_owner(&current.scope)
                    && previous.scope.turn_id == current.scope.turn_id
                    && previous.scope.item_id.is_some() != current.scope.item_id.is_some()
                    && previous.value.state == TaskState::Completed
                    && current.value.state == TaskState::Completed
                {
                    if current.value.summary.is_some() {
                        *index = entry.index;
                    }
                    paired_compactions.insert((*run_id, *index));
                    continue;
                }
                out.push(DisplayRow::Compaction {
                    run_id: entry.run_id,
                    index: entry.index,
                });
            }
            RowKind::Notice => {
                let Some(notice) = rv.notices.get(entry.index) else {
                    continue;
                };
                if notice.value.retry.is_none() {
                    let root = rv.remote_session_id.as_deref();
                    let is_root = notice.scope.is_root(root);
                    let text = notice.value.text.trim();
                    let repeats_ending = is_root
                        && (legacy_limit_notice == Some(text)
                            || notice.value.level == fastvibe_core::harness::NoticeLevel::Error
                                && rv.state == Some(RunState::Failed)
                                && rv.error.as_deref().map(str::trim) == Some(text));
                    if text.is_empty()
                        || repeats_ending
                        || rv.compactions.iter().any(|c| {
                            // Legacy lifecycle warnings have an empty root scope.
                            (c.scope.same_owner(&notice.scope) || is_root && c.scope.is_root(root))
                                && c.value.error.as_deref().map(str::trim) == Some(text)
                        })
                    {
                        continue;
                    }
                }
                out.push(DisplayRow::Notice {
                    run_id: entry.run_id,
                    index: entry.index,
                });
            }
        }
    }

    if whitespace_fragments {
        remove_blank_rows(&mut out, rv);
    }
    // Place the ending after this turn's content, both live and during replay.
    let streaming = writing_row(&out, run.run_id, &run.view).is_some();
    let changes_card =
        run.view.state.is_some_and(RunState::is_terminal) && files::has_turn_changes(&run.view);
    let end_with_user = ending.is_some_and(ending::Ending::is_stop_tag)
        && !changes_card
        && out.last().is_some_and(|row| row.is_turn_prompt(rv))
        && !out
            .iter()
            .any(|row| row.message(rv).is_some_and(|m| m.role == Role::Assistant));
    if changes_card {
        out.push(DisplayRow::FileChanges { run_id: run.run_id });
    }
    if matches!(
        ending,
        Some(
            ending::Ending::Failed
                | ending::Ending::Reported(
                    fastvibe_core::harness::ending::TurnEndReason::OutOfCredit
                )
        )
    ) {
        out.push(DisplayRow::Error { run_id: run.run_id });
    } else if (ending.is_some_and(ending::Ending::is_stop_tag)
        || ending == Some(ending::Ending::Interrupted))
        && !end_with_user
    {
        out.push(DisplayRow::Stopped { run_id: run.run_id });
    } else if run.view.state.is_some_and(RunState::is_active)
        && !streaming
        && rv.pending_retry.is_none()
    {
        out.push(DisplayRow::LiveTurn { run_id: run.run_id });
    }
    out
}
