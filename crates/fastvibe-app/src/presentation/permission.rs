//! Present the proposed operation independently of the adapter that requested it.
use super::*;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionPreview {
    Plan {
        markdown: String,
        additional_input: Option<String>,
    },
    Diff {
        path: Option<String>,
        diff: String,
    },
    Command {
        command: String,
        cwd: Option<String>,
    },
    Json(String),
}

pub fn tool_permission_preview(
    tool: Option<&str>,
    input: Option<&Value>,
) -> Option<PermissionPreview> {
    if let Some(markdown) = submitted_plan(tool, input) {
        let mut rest = input?.as_object()?.clone();
        rest.remove("plan");
        return Some(PermissionPreview::Plan {
            markdown: markdown.to_owned(),
            additional_input: (!rest.is_empty())
                .then(|| serde_json::to_string_pretty(&rest).unwrap_or_default()),
        });
    }
    permission_preview(input)
}

/// Extracts a visual preview (diff, shell command, or pretty JSON) from a
/// permission request's structured input without assuming a single harness.
pub fn permission_preview(input: Option<&Value>) -> Option<PermissionPreview> {
    let value = input?;
    if let Some(obj) = value.as_object() {
        let path = obj
            .get("file_path")
            .or_else(|| obj.get("path"))
            .or_else(|| obj.get("file"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(diff) = obj
            .get("diff")
            .or_else(|| obj.get("patch"))
            .and_then(Value::as_str)
            && !diff.trim().is_empty()
        {
            return Some(PermissionPreview::Diff {
                path,
                diff: diff.to_string(),
            });
        }
        let old = obj
            .get("old_string")
            .or_else(|| obj.get("oldString"))
            .or_else(|| obj.get("before"))
            .and_then(Value::as_str);
        let new = obj
            .get("new_string")
            .or_else(|| obj.get("newString"))
            .or_else(|| obj.get("after"))
            .and_then(Value::as_str);
        if let (Some(old), Some(new)) = (old, new) {
            return Some(PermissionPreview::Diff {
                path,
                diff: synthesize_edit_diff(old, new),
            });
        }
        let cmd = obj
            .get("command")
            .or_else(|| obj.get("cmd"))
            .and_then(|cmd| {
                if let Some(text) = cmd.as_str() {
                    return Some(text.to_owned());
                }
                let argv = cmd
                    .as_array()?
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()?;
                shlex::try_join(argv).ok()
            });
        if let Some(command) = cmd.filter(|s| !s.trim().is_empty()) {
            let cwd = obj
                .get("cwd")
                .or_else(|| obj.get("workdir"))
                .and_then(Value::as_str)
                .map(str::to_string);
            return Some(PermissionPreview::Command { command, cwd });
        }
    }
    Some(PermissionPreview::Json(
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub struct ApprovalPath {
    pub label: String,
    pub counts: Option<(usize, usize)>,
}

pub struct PermissionCard<'a> {
    pub action: String,
    pub target: Option<String>,
    pub reason: Option<&'a str>,
    pub paths: Vec<ApprovalPath>,
    pub files: &'a [FileChange],
    pub preview: Option<PermissionPreview>,
    pub extra: Option<String>,
    pub access: Vec<String>,
}

impl<'a> PermissionCard<'a> {
    pub fn new(request: &'a Interaction, directory: Option<&Path>) -> Option<Self> {
        let InteractionBody::Permission {
            tool,
            input,
            description,
            files,
            ..
        } = &request.body
        else {
            return None;
        };
        let args = input.as_ref();
        let tool = tool.as_deref();
        let preview = if files.is_empty() {
            tool_permission_preview(tool, args)
        } else {
            None
        };
        let paths = approval_paths(files, args, preview.as_ref(), directory);
        let action = match (&preview, tool) {
            (Some(PermissionPreview::Plan { .. }), _) | (_, Some("ExitPlanMode")) => "审批计划",
            (Some(PermissionPreview::Command { .. }), _)
            | (_, Some("commandExecution" | "Bash")) => "执行命令",
            (Some(PermissionPreview::Diff { .. }), _)
            | (_, Some("fileChange" | "Edit" | "Write" | "MultiEdit")) => "修改文件",
            (_, Some("Read")) => "读取文件",
            (_, Some("LS")) => "查看目录",
            (_, Some("WebFetch" | "web_fetch")) => "读取网页",
            (_, Some("Grep" | "Glob" | "WebSearch")) => "搜索",
            (_, Some("permissions")) => "申请额外权限",
            _ if description.as_deref() != Some(request.title.as_str())
                && !matches!(request.title.as_str(), "" | "Permission") =>
            {
                &request.title
            }
            _ => "请求审批",
        };
        let target = match &preview {
            Some(PermissionPreview::Command { command, .. }) => {
                command.lines().next().map(str::to_owned)
            }
            _ if paths.len() > 1 => Some(format!("{} 个文件", paths.len())),
            _ if !paths.is_empty() => Some(paths[0].label.clone()),
            _ => args
                .and_then(|a| {
                    ["url", "pattern", "query"]
                        .iter()
                        .find_map(|key| a[key].as_str())
                })
                .map(str::to_owned)
                .or_else(|| {
                    tool.filter(|_| action == "请求审批").map(|name| {
                        if name.starts_with("mcp__") {
                            super::mcp_target(name, None)
                        } else {
                            name.to_owned()
                        }
                    })
                }),
        };
        let reason = description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                (!matches!(request.title.as_str(), "请求审批" | "Permission" | "")
                    && request.title != action)
                    .then_some(request.title.as_str())
            });
        let access = access_labels(tool, args);
        let extra = additional_arguments(args, preview.as_ref(), files);
        Some(Self {
            action: action.into(),
            target,
            reason,
            paths,
            files,
            preview,
            extra,
            access,
        })
    }
    pub fn summary(&self) -> String {
        self.target.as_ref().map_or_else(
            || self.action.clone(),
            |target| format!("{} · {target}", self.action),
        )
    }
    pub fn has_details(&self) -> bool {
        self.preview.is_some() || !self.files.is_empty() || self.extra.is_some()
    }
}

fn approval_paths(
    files: &[FileChange],
    args: Option<&Value>,
    preview: Option<&PermissionPreview>,
    directory: Option<&Path>,
) -> Vec<ApprovalPath> {
    let short = |path: &str| {
        directory
            .and_then(|dir| Path::new(path).strip_prefix(dir).ok())
            .and_then(Path::to_str)
            .filter(|p| !p.is_empty())
            .unwrap_or(path)
            .to_owned()
    };
    let path = args.and_then(|a| a["file_path"].as_str().or_else(|| a["path"].as_str()));
    let mut paths: Vec<ApprovalPath> = vec![];
    let mut indices = BTreeMap::new();
    let replace_all = args.is_some_and(replaces_all);
    for f in files {
        let label = short(&f.path);
        let label = f
            .old_path
            .as_deref()
            .map(|old| format!("{} → {label}", short(old)))
            .unwrap_or(label);
        let counts = if replace_all {
            None
        } else {
            file_change_counts(f)
        };
        let i = *indices.entry(label.clone()).or_insert_with(|| {
            paths.push(ApprovalPath {
                label,
                counts: Some((0, 0)),
            });
            paths.len() - 1
        });
        paths[i].counts = paths[i]
            .counts
            .zip(counts)
            .map(|((a, b), (c, d))| (a + c, b + d));
    }
    if paths.is_empty()
        && let Some(path) = path
    {
        let counts = match preview {
            Some(PermissionPreview::Diff { diff, .. }) if !replace_all => {
                Some(diff_stats(&parse_unified_diff(diff)))
            }
            _ => None,
        };
        paths.push(ApprovalPath {
            label: short(path),
            counts,
        });
    }
    paths
}

fn replaces_all(a: &Value) -> bool {
    a["replace_all"] == true
        || a["edits"]
            .as_array()
            .is_some_and(|e| e.iter().any(|v| v["replace_all"] == true))
}

fn access_labels(tool: Option<&str>, args: Option<&Value>) -> Vec<String> {
    let mut access = vec![];
    if let Some(a) = args {
        let permissions = if tool == Some("permissions") {
            a
        } else {
            &a["additionalPermissions"]
        };
        if permissions["network"]["enabled"] == true {
            access.push("允许访问网络".into());
        }
        for (key, verb) in [("read", "读取"), ("write", "写入")] {
            for path in permissions["fileSystem"][key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                access.push(format!("{verb} {path}"));
            }
        }
        if let Some(host) = a["networkApprovalContext"]["host"].as_str() {
            access.push(format!("访问主机 {host}"));
        }
        if let Some(root) = a["grantRoot"].as_str() {
            access.push(format!("写入目录 {root}"));
        }
        if replaces_all(a) {
            access.push("替换全部匹配项".into());
        }
    }
    access
}

/// Preserve arguments not covered by the human-readable command or file preview.
fn additional_arguments(
    args: Option<&Value>,
    preview: Option<&PermissionPreview>,
    files: &[FileChange],
) -> Option<String> {
    let args = args?.as_object()?;
    let covered: &[&str] = match preview {
        Some(PermissionPreview::Command { .. }) => {
            &["command", "cmd", "cwd", "workdir", "description"]
        }
        Some(PermissionPreview::Diff { .. }) => &[
            "file_path",
            "file",
            "path",
            "diff",
            "patch",
            "old_string",
            "new_string",
            "oldString",
            "newString",
            "before",
            "after",
        ],
        None if !files.is_empty() => &["file_path", "old_string", "new_string", "content"],
        _ => return None,
    };
    let mut rest = serde_json::Map::new();
    for (key, value) in args {
        if covered.contains(&key.as_str()) {
            continue;
        }
        if key == "edits"
            && !files.is_empty()
            && let Some(edits) = value.as_array()
        {
            let options: Vec<_> = edits
                .iter()
                .map(|edit| {
                    edit.as_object()
                        .map(|fields| {
                            Value::Object(
                                fields
                                    .iter()
                                    .filter(|(k, _)| {
                                        !matches!(k.as_str(), "old_string" | "new_string")
                                    })
                                    .map(|(k, v)| (k.clone(), v.clone()))
                                    .collect(),
                            )
                        })
                        .unwrap_or_else(|| edit.clone())
                })
                .collect();
            if options
                .iter()
                .any(|v| v.as_object().is_none_or(|o| !o.is_empty()))
            {
                rest.insert(key.clone(), Value::Array(options));
            }
        } else {
            rest.insert(key.clone(), value.clone());
        }
    }
    (!rest.is_empty()).then(|| serde_json::to_string_pretty(&rest).unwrap_or_default())
}

/// Link approvals to uniquely identified tool calls in this turn. The latest
/// request for a call owns its execution details; every decision keeps its row.
pub(super) fn approved_tools(
    events: &[&TimelineEntry],
    view: &ViewState,
) -> (BTreeMap<usize, usize>, BTreeSet<usize>) {
    let root = view.remote_session_id.as_deref();
    let mut requests = BTreeMap::new();
    for entry in events.iter().filter(|e| e.kind == RowKind::Interaction) {
        let Some(request) = view.interactions.get(entry.index) else {
            continue;
        };
        let InteractionBody::Permission { call, tool, .. } = &request.value.body else {
            continue;
        };
        if tool.as_deref() == Some("ExitPlanMode") {
            continue;
        }
        let mut tools = view.tools.iter().enumerate().filter(|(_, item)| {
            if let Some(call) = call {
                call.matches(&item.scope, &item.value)
            } else {
                request.scope.item_id.as_deref() == Some(&item.value.id)
                    && (request.scope.same_owner(&item.scope)
                        || root.is_some()
                            && request.scope.is_root(root)
                            && item.scope.is_root(root))
                    && request
                        .scope
                        .turn_id
                        .as_ref()
                        .zip(item.scope.turn_id.as_ref())
                        .is_none_or(|(a, b)| a == b)
            }
        });
        let Some((index, item)) = tools.next() else {
            continue;
        };
        if tools.next().is_some()
            || item.value.name == "ExitPlanMode"
            || delegated_task_represents_tool(view, item)
        {
            continue;
        }
        let accepted = request.value.state == InteractionState::Resolved
            && (request.value.reply.is_none()
                || matches!(&request.value.reply,
                Some(InteractionReply::Choice(id)) if matches!(id.as_str(), "approve" | "approve_session")));
        requests.insert(
            index,
            (entry.index, accepted || has_execution_result(&item.value)),
        );
    }
    let owned = requests.keys().copied().collect();
    let linked = requests
        .into_iter()
        .filter_map(|(tool, (request, visible))| visible.then_some((request, tool)))
        .collect();
    (linked, owned)
}

fn has_execution_result(tool: &ToolView) -> bool {
    use fastvibe_core::harness::ToolStatus;
    matches!(
        tool.display_status(),
        ToolStatus::Completed | ToolStatus::Failed
    ) || tool.exit_code.is_some()
        || tool.error.is_some()
        || !tool.output.is_empty()
        || [&tool.stdout, &tool.stderr, &tool.combined_output]
            .into_iter()
            .flatten()
            .any(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::approved_tools;
    use crate::presentation::{RowKind, TimelineEntry};
    use fastvibe_core::harness::{ToolStatus, model::*};
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    #[test]
    fn repeated_approvals_never_invent_an_execution_and_only_one_row_gets_a_result() {
        let mut tool = ToolView::new("edit".into());
        let scope = Scope {
            session_id: Some("root".into()),
            item_id: Some(tool.id.clone()),
            ..Scope::default()
        };
        let request = |id: &str, reply: Option<InteractionReply>| Scoped {
            scope: scope.clone(),
            value: Interaction {
                id: id.into(),
                title: "Edit file".into(),
                body: InteractionBody::Permission {
                    tool: Some("Edit".into()),
                    call: None,
                    files: vec![],
                    input: None,
                    description: None,
                    choices: vec![],
                },
                state: if reply.is_some() {
                    InteractionState::Resolved
                } else {
                    InteractionState::Pending
                },
                followup: None,
                reply,
            },
        };
        let mut view = ViewState {
            remote_session_id: Some("root".into()),
            tools: vec![Scoped {
                scope: scope.clone(),
                value: tool.clone(),
            }],
            interactions: vec![
                request("first", Some(InteractionReply::Choice("approve".into()))),
                request("second", None),
            ],
            ..Default::default()
        };
        let event = |kind, index| TimelineEntry {
            run_id: Uuid::nil(),
            kind,
            index,
        };
        let events = [
            event(RowKind::Tool, 0),
            event(RowKind::Interaction, 0),
            event(RowKind::Interaction, 1),
        ];
        let events: Vec<_> = events.iter().collect();
        assert_eq!(
            approved_tools(&events, &view),
            (BTreeMap::new(), BTreeSet::from([0]))
        );
        view.interactions[1] = request("second", Some(InteractionReply::Choice("deny".into())));
        assert_eq!(
            approved_tools(&events, &view),
            (BTreeMap::new(), BTreeSet::from([0]))
        );
        tool.status = ToolStatus::Failed;
        tool.stderr = Some("file is read-only".into());
        view.tools[0].value = tool;
        assert_eq!(
            approved_tools(&events, &view),
            (BTreeMap::from([(1, 0)]), BTreeSet::from([0]))
        );
    }
}
