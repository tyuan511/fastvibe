use fastvibe_app::presentation::*;
use fastvibe_core::{
    Role,
    harness::{model::*, *},
    repository::{MessageRepository, Repository},
};
use serde_json::json;
use std::collections::BTreeMap;

fn field() -> FormField {
    FormField {
        id: "count".into(),
        title: Some("Count".into()),
        description: None,
        kind: FieldKind::Integer,
        required: true,
        secret: false,
        choices: vec![],
        choice_labels: vec![],
        unique_items: false,
        format: None,
        default: None,
        fields: vec![],
        items: None,
        minimum: Some(1.),
        maximum: Some(5.),
        min_length: None,
        max_length: None,
    }
}
fn request(body: InteractionBody) -> Interaction {
    Interaction {
        id: "request".into(),
        title: "Input".into(),
        followup: None,
        reply: None,
        state: InteractionState::Pending,
        body,
    }
}
#[test]
fn forms_preserve_string_values_and_validate_constraints_before_dispatch() {
    let mut name = field();
    name.id = "name".into();
    name.kind = FieldKind::String;
    name.min_length = Some(2);
    name.max_length = Some(8);
    name.minimum = None;
    name.maximum = None;
    let fields = vec![field(), name];
    let request = request(InteractionBody::Form {
        server: None,
        message: None,
        page: None,
        fields: fields.clone(),
        url: None,
        supported: true,
    });
    let values = BTreeMap::from([
        ("count".into(), "3".into()),
        ("name".into(), "false".into()),
    ]);
    let response = form_response(&fields, &values).unwrap();
    validate_response(&request, &response).unwrap();
    assert_eq!(
        response,
        InteractionResponse::Form(BTreeMap::from([
            ("count".into(), json!(3)),
            ("name".into(), json!("false"))
        ]))
    );
    for count in ["0", "6", "1.5", "true", "\"3\""] {
        let values = BTreeMap::from([("count".into(), count.into()), ("name".into(), "ok".into())]);
        let response = form_response(&fields, &values).unwrap();
        assert!(validate_response(&request, &response).is_err(), "{count}");
    }
    assert!(form_response(&fields, &BTreeMap::new()).is_err());
}
#[test]
fn nested_forms_validate_enum_arrays_and_unknown_fields() {
    let mut array = field();
    array.id = "numbers".into();
    array.kind = FieldKind::Array;
    array.items = Some(Box::new(field()));
    array.min_length = Some(1);
    array.max_length = Some(2);
    array.minimum = None;
    array.maximum = None;
    let mut object = field();
    object.id = "data".into();
    object.kind = FieldKind::Object;
    object.fields = vec![array];
    object.minimum = None;
    object.maximum = None;
    let request = request(InteractionBody::Form {
        server: None,
        message: None,
        page: None,
        fields: vec![object],
        url: None,
        supported: true,
    });
    for value in [json!({"numbers":[1,5]}), json!({"numbers":[3]})] {
        validate_response(
            &request,
            &InteractionResponse::Form(BTreeMap::from([("data".into(), value)])),
        )
        .unwrap();
    }
    for value in [
        json!({"numbers":[]}),
        json!({"numbers":[1,2,3]}),
        json!({"numbers":[8]}),
        json!({"numbers":[1],"extra":true}),
    ] {
        assert!(
            validate_response(
                &request,
                &InteractionResponse::Form(BTreeMap::from([("data".into(), value)]))
            )
            .is_err()
        );
    }
}
#[test]
fn questions_require_answers_and_do_not_default_to_a_choice() {
    let q = Question {
        id: "q".into(),
        title: None,
        text: "Choose".into(),
        options: vec![Choice {
            id: "a".into(),
            label: "A".into(),
            description: None,
        }],
        multiple: true,
        allow_text: false,
        skippable: false,
        secret: false,
    };
    let request = request(InteractionBody::Questions(vec![q]));
    for answers in [
        BTreeMap::new(),
        BTreeMap::from([("q".into(), vec![])]),
        BTreeMap::from([("q".into(), vec!["x".into()])]),
    ] {
        assert!(validate_response(&request, &InteractionResponse::Answers(answers)).is_err());
    }
    validate_response(
        &request,
        &InteractionResponse::Answers(BTreeMap::from([("q".into(), vec!["a".into()])])),
    )
    .unwrap();
}
#[test]
fn unsupported_and_resolved_interactions_never_submit_an_approval() {
    let form = request(InteractionBody::Form {
        server: None,
        message: None,
        page: None,
        fields: vec![],
        url: None,
        supported: false,
    });
    assert!(validate_response(&form, &InteractionResponse::Form(BTreeMap::new())).is_err());
    validate_response(&form, &InteractionResponse::Cancel).unwrap();
    let service = request(InteractionBody::Service {
        kind: "auth".into(),
    });
    assert!(validate_response(&service, &InteractionResponse::Choice("approve".into())).is_err());
    let mut dialog = request(InteractionBody::Dialog {
        choices: vec![Choice {
            id: "continue".into(),
            label: "Continue".into(),
            description: None,
        }],
    });
    validate_response(&dialog, &InteractionResponse::Choice("continue".into())).unwrap();
    dialog.state = InteractionState::Interrupted;
    assert!(validate_response(&dialog, &InteractionResponse::Choice("continue".into())).is_err());
}
#[test]
fn transcript_links_and_images_cannot_implicitly_open_files_or_app_schemes() {
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ssh://host",
        "https://user:secret@example.com",
        "/tmp/file",
        "data:text/html,<script>bad</script>",
    ] {
        assert!(web_url(url).is_none(), "{url}");
    }
    assert_eq!(
        web_url("https://example.com/x?q=1"),
        Some("https://example.com/x?q=1".into())
    );
    let source = "# Title\n\n![alt](https://example.com/image.png)\n\n![local](/etc/passwd)\n\n<img src=\"file:///secret\">\n\n```\n![code](untouched)\n```";
    let safe = safe_markdown(source);
    assert!(safe.contains("[图片](https://example.com/image.png)"));
    assert!(!safe.contains("![local]"));
    assert!(!safe.contains("<img"));
    assert!(safe.contains("![code](untouched)"));
    assert!(safe.contains("# Title"));
}
#[test]
fn every_normalized_display_category_has_a_timeline_row() {
    let repo = Repository::memory().unwrap();
    let project = repo.add_project(std::env::temp_dir()).unwrap();
    let session = repo.create_session(project).unwrap();
    let run = repo.prepare(session, "hello").unwrap().run_id;
    let changes = vec![
        Change::Plan(PlanView {
            id: "plan".into(),
            entries: vec![],
            text: "plan".into(),
            explanation: None,
            final_: true,
            ..Default::default()
        }),
        Change::Usage(UsageView {
            id: "usage".into(),
            scope: UsageScope::Session,
            model: None,
            tokens: TokenUsage::default(),
            cost_usd: None,
            context_window: None,
            max_output_tokens: None,
            duration_ms: None,
        }),
        Change::Interaction(request(InteractionBody::Service {
            kind: "test".into(),
        })),
        Change::Diff {
            id: "diff".into(),
            diff: "diff".into(),
            files: vec![],
        },
        Change::Activity(Activity {
            id: "activity".into(),
            kind: "hook".into(),
            title: "hook".into(),
            state: TaskState::Completed,
            detail: None,
            progress: None,
        }),
        Change::Compaction(CompactionView {
            state: TaskState::Completed,
            trigger: None,
            before_tokens: Some(100),
            after_tokens: Some(10),
            duration_ms: None,
            summary: None,
            error: None,
        }),
        Change::RateLimits(vec![RateLimit {
            pool: None,
            id: "limit".into(),
            label: None,
            used_percent: Some(50.),
            resets_at: None,
            window_minutes: Some(60),
            status: None,
        }]),
        Change::Notice {
            retry: None,
            level: NoticeLevel::Info,
            text: "notice".into(),
        },
        Change::Tool(Box::new(ToolView::new("tool".into()))),
        Change::Task(Box::new(TaskView::new("task".into()))),
    ];
    for change in changes {
        repo.apply(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent::root(change))),
        )
        .unwrap();
    }
    let view = repo.session_view(session).unwrap();
    let page = repo
        .session_changes(
            fastvibe_core::repository::ViewCursor {
                session_id: session,
                sequence: 0,
            },
            1000,
        )
        .unwrap();
    let mut order = vec![];
    for change in &page.changes {
        record_order(&mut order, &view, change);
    }
    for kind in [
        RowKind::RunStatus,
        RowKind::Message,
        RowKind::Tool,
        RowKind::Task,
        RowKind::Plan,
        RowKind::Interaction,
        RowKind::Diff,
        RowKind::Activity,
        RowKind::Compaction,
        RowKind::RateLimit,
        RowKind::Usage,
        RowKind::Notice,
    ] {
        assert!(order.iter().any(|r| r.kind == kind), "{kind:?}");
    }
}

#[test]
fn session_status_ranks_waiting_over_running_and_running_over_failure() {
    use fastvibe_core::harness::RunState as State;
    // Pending interactions win everything, even a live run.
    assert_eq!(
        session_status(State::Running, true, true),
        SessionStatus::WaitingForYou
    );
    // A persisted Waiting state survives restarts as waiting-for-you.
    assert_eq!(
        session_status(State::Waiting, false, false),
        SessionStatus::WaitingForYou
    );
    // A live run beats a stale Failed state on disk.
    assert_eq!(
        session_status(State::Failed, true, false),
        SessionStatus::Running
    );
    // Starting/running without a local run handle (another window) still runs.
    assert_eq!(
        session_status(State::Starting, false, false),
        SessionStatus::Running
    );
    // Failure is visible only when nothing is active.
    assert_eq!(
        session_status(State::Failed, false, false),
        SessionStatus::Failed
    );
    // Terminal quiet states are idle — the sidebar draws no dot for them.
    for state in [State::Completed, State::Stopped, State::Interrupted] {
        assert_eq!(session_status(state, false, false), SessionStatus::Idle);
    }
}

#[test]
fn unified_diff_parser_tracks_line_numbers_and_stats() {
    let raw = "\
diff --git a/src/lib.rs b/src/lib.rs
index 123..456 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -10,4 +10,5 @@ pub fn demo() {
 let a = 1;
-let b = 2;
+let b = 3;
+let c = 4;
 a + b
";
    let lines = parse_unified_diff(raw);
    assert_eq!(diff_stats(&lines), (2, 1));
    assert_eq!(lines[0].kind, DiffLineKind::Hunk);
    assert_eq!(lines[1].old_line, Some(10));
    assert_eq!(lines[1].new_line, Some(10));
    assert_eq!(lines[2].kind, DiffLineKind::Removed);
    assert_eq!(lines[2].old_line, Some(11));
    assert_eq!(lines[2].new_line, None);
    assert_eq!(lines[3].kind, DiffLineKind::Added);
    assert_eq!(lines[3].old_line, None);
    assert_eq!(lines[3].new_line, Some(11));
    assert_eq!(lines[4].new_line, Some(12));
    assert_eq!(lines[5].old_line, Some(12));
    assert_eq!(lines[5].new_line, Some(13));
}

#[test]
fn turn_patch_keeps_file_names_and_hunk_content_that_looks_like_headers() {
    let patch = "diff --git a/one b/one\n--- a/one\n+++ b/one\n@@ -1 +1 @@\n--- old\n+++ new\ndiff --git a/two b/two\n@@ -0,0 +1 @@\n+second";
    let rows = diff_rows(patch, true);
    assert_eq!(diff_stats(&rows), (2, 1));
    assert_eq!(rows[0].text, "a/one b/one");
    assert_eq!(rows[2].text, "-- old");
    assert_eq!(rows[3].text, "++ new");
    assert_eq!(rows[4].text, "a/two b/two");
    assert_eq!(rows.last().unwrap().new_line, Some(1));
}

#[test]
fn permission_preview_detects_diffs_edits_and_commands() {
    let edit = json!({
        "file_path": "src/main.rs",
        "old_string": "fn main() {\n    old();\n}",
        "new_string": "fn main() {\n    new();\n}"
    });
    match permission_preview(Some(&edit)) {
        Some(PermissionPreview::Diff { path, diff }) => {
            assert_eq!(path.as_deref(), Some("src/main.rs"));
            let lines = parse_unified_diff(&diff);
            assert_eq!(diff_stats(&lines), (1, 1));
        }
        other => panic!("unexpected preview: {other:?}"),
    }

    let cmd = json!({ "command": "cargo test", "cwd": "/tmp" });
    assert_eq!(
        permission_preview(Some(&cmd)),
        Some(PermissionPreview::Command {
            command: "cargo test".into(),
            cwd: Some("/tmp".into())
        })
    );
}

#[test]
fn plan_and_context_summaries_use_latest_snapshots() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 1,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id: uuid::Uuid::nil(),
            harness: HarnessId::Codex,
            view: ViewState {
                plans: vec![Scoped {
                    scope: Scope::default(),
                    value: PlanView {
                        id: "p1".into(),
                        entries: vec![
                            PlanEntry {
                                content: "Step 1".into(),
                                priority: None,
                                status: "completed".into(),
                            },
                            PlanEntry {
                                content: "Step 2".into(),
                                priority: None,
                                status: "in_progress".into(),
                            },
                        ],
                        text: String::new(),
                        explanation: None,
                        final_: false,
                        ..Default::default()
                    },
                }],
                usage: vec![Scoped {
                    scope: Scope::default(),
                    value: UsageView {
                        id: "u1".into(),
                        scope: UsageScope::LastRequest,
                        model: None,
                        tokens: TokenUsage {
                            total: Some(15_000),
                            ..Default::default()
                        },
                        cost_usd: None,
                        context_window: Some(200_000),
                        max_output_tokens: None,
                        duration_ms: None,
                    },
                }],
                ..Default::default()
            },
        }],
    };
    let plan = active_plan_summary(&view).unwrap();
    assert_eq!(plan.completed, 1);
    assert_eq!(plan.total, 2);
    assert_eq!(plan.active_step, Some("Step 2"));
    assert_eq!(context_usage_percent(&view), Some(8));
}

#[test]
fn recommended_tag_splits_cleanly() {
    assert_eq!(
        split_recommended_tag("UUID (Recommended)"),
        ("UUID", Some("Recommended"))
    );
    assert_eq!(
        split_recommended_tag("方案 A（推荐）"),
        ("方案 A", Some("推荐"))
    );
    assert_eq!(
        split_recommended_tag("Plain choice"),
        ("Plain choice", None)
    );
}

#[test]
fn tool_summary_and_kind_handle_claude_and_codex_tools() {
    let mut read = ToolView::new("t1".into());
    read.name = "Read".into();
    read.input = Some(json!({"file_path": "src/main.rs"}));
    assert_eq!(tool_summary(&read), "读取文件 · src/main.rs");

    let mut grep = ToolView::new("t2".into());
    grep.name = "Grep".into();
    grep.input = Some(json!({"pattern": "group_hover"}));
    assert_eq!(tool_summary(&grep), "搜索 · group_hover");
    assert_eq!(effective_tool_kind(&grep), ToolKind::Search);

    let mut cmd = ToolView::new("t3".into());
    cmd.name = "commandExecution".into();
    cmd.kind = ToolKind::Command;
    assert_eq!(tool_summary(&cmd), "执行命令");
}

#[test]
fn task_headings_keep_human_descriptions_and_identify_followup_actions() {
    let mut task = TaskView::new(uuid::Uuid::new_v4().to_string());
    task.title = Some("/root/reviewer".into());
    assert_eq!(task_display_name(&task), None);
    task.agent_id = Some(task.id.clone());
    task.title = Some(format!(" {} ", task.id));
    task.description = Some(" /root/reviewer ".into());
    assert_eq!(task_display_name(&task), None);
    assert_eq!(task_description(&task), None);
    task.duration_ms = Some(3800);
    task.progress = Some(Progress {
        message: Some("/root/reviewer".into()),
        elapsed_ms: task.duration_ms,
        ..Default::default()
    });
    assert_eq!(task_progress(&task), None);
    task.summary = Some("Read two files".into());
    task.progress
        .as_mut()
        .unwrap()
        .message
        .clone_from(&task.summary);
    task.progress.as_mut().unwrap().current = Some(2.);
    assert_eq!(
        task_progress(&task),
        Some(Progress {
            current: Some(2.),
            ..Default::default()
        })
    );
    task.description = Some("/root/project 的配置需要检查".into());
    assert_eq!(task_display_name(&task), task.description.as_deref());
    for (name, expected) in [
        ("wait", "等待任务"),
        ("closeAgent", "结束任务"),
        ("sendInput", "补充任务说明"),
    ] {
        let mut tool = ToolView::new("activity".into());
        tool.kind = ToolKind::Agent;
        tool.name = name.into();
        tool.input = Some(json!({"receiverThreadIds":[task.id],"senderThreadId":"internal"}));
        assert_eq!(tool_summary(&tool), expected);
    }
}

#[test]
fn context_usage_percent_pairs_claude_message_usage_with_model_window() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let mut view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 1,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id: uuid::Uuid::nil(),
            harness: HarnessId::ClaudeCode,
            view: ViewState {
                usage: vec![
                    Scoped {
                        scope: Scope::default(),
                        value: UsageView {
                            id: "message:m1".into(),
                            scope: UsageScope::Message,
                            model: Some("claude-sonnet-4-6".into()),
                            tokens: TokenUsage {
                                input: Some(1_000),
                                cache_read: Some(19_000),
                                output: Some(500),
                                ..Default::default()
                            },
                            cost_usd: None,
                            context_window: None,
                            max_output_tokens: None,
                            duration_ms: None,
                        },
                    },
                    Scoped {
                        scope: Scope::default(),
                        value: UsageView {
                            id: "model:claude-sonnet-4-6".into(),
                            scope: UsageScope::Model,
                            model: Some("claude-sonnet-4-6".into()),
                            tokens: TokenUsage {
                                input: Some(80_000),
                                ..Default::default()
                            },
                            cost_usd: Some(0.1),
                            context_window: Some(200_000),
                            max_output_tokens: None,
                            duration_ms: None,
                        },
                    },
                ],
                ..Default::default()
            },
        }],
    };
    assert_eq!(
        context_usage(&view),
        Some(ContextUsage {
            used: Some(20_500),
            window: Some(200_000)
        })
    );
    // A later turn total and a different model's larger window describe other scopes.
    let usage = &mut view.runs[0].view.usage;
    let mut turn = usage[0].clone();
    turn.value.scope = UsageScope::Turn;
    turn.value.tokens.total = Some(900_000);
    usage.push(turn);
    let mut different_model = usage[1].clone();
    different_model.value.model = Some("other-model".into());
    different_model.value.context_window = Some(1_000_000);
    usage.push(different_model);
    assert_eq!(context_usage_percent(&view), Some(10));
    view.runs[0].view.usage.remove(1);
    assert_eq!(
        context_usage(&view),
        Some(ContextUsage {
            used: Some(20_500),
            window: None
        })
    );
    view.runs[0].view.usage.remove(0);
    assert_eq!(context_usage(&view), None);
    view.runs[0].view.model = Some("other-model".into());
    assert_eq!(
        context_usage(&view),
        Some(ContextUsage {
            used: None,
            window: Some(1_000_000)
        })
    );
}

#[test]
fn project_display_rows_unifies_reasoning_tools_and_filters_noise() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let run_id = uuid::Uuid::new_v4();
    let user_msg = MessageView {
        phase: None,
        id: "u1".into(),
        role: Role::User,
        blocks: vec![ContentBlock::Text {
            text: "Inspect Cargo.toml".into(),
            citations: vec![],
        }],
        state: RunState::Completed,
        final_: true,
    };
    let thinking_1 = MessageView {
        phase: None,
        id: "t1".into(),
        role: Role::Assistant,
        blocks: vec![ContentBlock::Thinking {
            text: "Checking workspace manifest".into(),
            signature: None,
        }],
        state: RunState::Completed,
        final_: true,
    };
    let empty_placeholder = MessageView {
        phase: None,
        id: "empty".into(),
        role: Role::Assistant,
        blocks: vec![ContentBlock::Text {
            text: "   ".into(),
            citations: vec![],
        }],
        state: RunState::Completed,
        final_: true,
    };
    let final_msg = MessageView {
        phase: None,
        id: "a1".into(),
        role: Role::Assistant,
        blocks: vec![ContentBlock::Text {
            text: "Looks good.".into(),
            citations: vec![],
        }],
        state: RunState::Completed,
        final_: true,
    };
    let mut read_tool = ToolView::new("tool-read".into());
    read_tool.name = "Read".into();
    read_tool.input = Some(json!({"file_path": "Cargo.toml"}));
    read_tool.status = ToolStatus::Completed;

    let mut todo_tool = ToolView::new("tool-todo".into());
    todo_tool.name = "TodoWrite".into();
    todo_tool.status = ToolStatus::Completed;

    let mut todo_task = TaskView::new("task-todo".into());
    todo_task.kind = Some("todo".into());
    todo_task.title = Some("Read file".into());

    let plan = PlanView {
        id: "plan".into(),
        entries: vec![PlanEntry {
            content: "Inspect Cargo.toml".into(),
            priority: None,
            status: "completed".into(),
        }],
        text: String::new(),
        explanation: None,
        final_: true,
        ..Default::default()
    };

    let diff = DiffView {
        id: "turn-diff".into(),
        diff: "@@ -1 +1 @@\n-old\n+new\n".into(),
        files: vec![],
    };

    let scope = || Scope::default();
    let view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 10,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id,
            harness: HarnessId::Codex,
            view: ViewState {
                state: Some(RunState::Completed),
                messages: vec![
                    Scoped {
                        scope: scope(),
                        value: user_msg,
                    },
                    Scoped {
                        scope: scope(),
                        value: thinking_1,
                    },
                    Scoped {
                        scope: scope(),
                        value: empty_placeholder,
                    },
                    Scoped {
                        scope: scope(),
                        value: final_msg,
                    },
                ],
                tools: vec![
                    Scoped {
                        scope: scope(),
                        value: read_tool,
                    },
                    Scoped {
                        scope: scope(),
                        value: todo_tool,
                    },
                ],
                tasks: vec![Scoped {
                    scope: scope(),
                    value: todo_task,
                }],
                plans: vec![Scoped {
                    scope: scope(),
                    value: plan,
                }],
                diffs: vec![Scoped {
                    scope: scope(),
                    value: diff,
                }],
                rate_limits: vec![Scoped {
                    scope: scope(),
                    value: RateLimit {
                        pool: None,
                        id: "primary".into(),
                        label: None,
                        used_percent: Some(15.0),
                        resets_at: None,
                        window_minutes: None,
                        status: Some("allowed".into()),
                    },
                }],
                usage: vec![Scoped {
                    scope: scope(),
                    value: UsageView {
                        id: "u".into(),
                        scope: UsageScope::Turn,
                        model: None,
                        tokens: TokenUsage::default(),
                        cost_usd: None,
                        context_window: None,
                        max_output_tokens: None,
                        duration_ms: None,
                    },
                }],
                ..Default::default()
            },
        }],
    };

    let timeline = vec![
        TimelineEntry {
            run_id,
            kind: RowKind::RunStatus,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Message,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Usage,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::RateLimit,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Message,
            index: 1,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Tool,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Tool,
            index: 1,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Task,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Message,
            index: 2,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Plan,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Diff,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Plan,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Diff,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::Message,
            index: 3,
        },
    ];

    let rows = project_display_rows(&timeline, Some(&view));
    assert_eq!(
        rows,
        vec![
            DisplayRow::Message {
                run_id,
                parts: vec![MessagePart {
                    message: 0,
                    block: 0
                }]
            },
            DisplayRow::StepGroup {
                run_id,
                items: vec![
                    StepItem::Thinking {
                        run_id,
                        message_index: 1,
                        block_index: 0,
                    },
                    StepItem::Tool { run_id, index: 0 },
                ],
            },
            DisplayRow::Message {
                run_id,
                parts: vec![MessagePart {
                    message: 3,
                    block: 0
                }]
            },
            DisplayRow::FileChanges { run_id },
        ]
    );
}

#[test]
fn project_display_rows_shows_live_turn_until_streaming_prose_or_error() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let run_id = uuid::Uuid::new_v4();
    let user_msg = MessageView {
        phase: None,
        id: "u1".into(),
        role: Role::User,
        blocks: vec![ContentBlock::Text {
            text: "Hello".into(),
            citations: vec![],
        }],
        state: RunState::Completed,
        final_: true,
    };
    let mut view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 1,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id,
            harness: HarnessId::ClaudeCode,
            view: ViewState {
                state: Some(RunState::Running),
                messages: vec![Scoped {
                    scope: Scope::default(),
                    value: user_msg,
                }],
                ..Default::default()
            },
        }],
    };
    let timeline = vec![
        TimelineEntry {
            run_id,
            kind: RowKind::Message,
            index: 0,
        },
        TimelineEntry {
            run_id,
            kind: RowKind::RunStatus,
            index: 0,
        },
    ];

    assert_eq!(
        project_display_rows(&timeline, Some(&view)),
        vec![
            DisplayRow::Message {
                run_id,
                parts: vec![MessagePart {
                    message: 0,
                    block: 0
                }]
            },
            DisplayRow::LiveTurn { run_id },
        ]
    );

    view.runs[0].view.state = Some(RunState::Failed);
    view.runs[0].view.error = Some("API timeout".into());
    assert_eq!(
        project_display_rows(&timeline, Some(&view)),
        vec![
            DisplayRow::Message {
                run_id,
                parts: vec![MessagePart {
                    message: 0,
                    block: 0
                }]
            },
            DisplayRow::Error { run_id },
        ]
    );
}

#[test]
fn mixed_message_blocks_keep_their_order_across_turn_states() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let run_id = uuid::Uuid::new_v4();
    let scope = Scope {
        session_id: Some("t".into()),
        agent_id: Some("t".into()),
        ..Default::default()
    };
    let mut view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::new_v4(),
            sequence: 0,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id,
            harness: HarnessId::Codex,
            view: ViewState {
                messages: vec![Scoped {
                    scope,
                    value: MessageView {
                        phase: None,
                        id: "m".into(),
                        role: Role::Assistant,
                        blocks: vec![
                            ContentBlock::text("I'll check"),
                            ContentBlock::Thinking {
                                text: "Reasoning".into(),
                                signature: None,
                            },
                            ContentBlock::text("Answer"),
                        ],
                        state: RunState::Running,
                        final_: false,
                    },
                }],
                state: Some(RunState::Running),
                error: Some("status detail".into()),
                ..Default::default()
            },
        }],
    };
    let timeline = [TimelineEntry {
        run_id,
        kind: RowKind::Message,
        index: 0,
    }];
    let message = |block| DisplayRow::Message {
        run_id,
        parts: vec![MessagePart { message: 0, block }],
    };
    let body = [
        message(0),
        DisplayRow::StepGroup {
            run_id,
            items: vec![StepItem::Thinking {
                run_id,
                message_index: 0,
                block_index: 1,
            }],
        },
        message(2),
    ];
    for (state, ending) in [
        (RunState::Running, None),
        (RunState::Completed, None),
        (RunState::Interrupted, Some(DisplayRow::Stopped { run_id })),
        (RunState::Failed, Some(DisplayRow::Error { run_id })),
    ] {
        view.runs[0].view.state = Some(state);
        let mut expected = body.to_vec();
        expected.extend(ending);
        assert_eq!(project_display_rows(&timeline, Some(&view)), expected);
    }
}

#[test]
fn completed_proposal_keeps_its_position_as_a_single_review_card() {
    use fastvibe_app::controller::Controller;
    use fastvibe_core::{harness::registry::HarnessRegistry, session::SessionBinding};
    let repo = Repository::memory().unwrap();
    let session = repo
        .create_session(repo.add_project(std::env::temp_dir()).unwrap())
        .unwrap();
    let run = repo.prepare(session, "Propose a plan").unwrap().run_id;
    let mut app = Controller::new(repo, HarnessRegistry::default()).unwrap();
    let mut parser = CodexParser::default();
    for frame in [
        json!({"method":"thread/started","params":{"thread":{"id":"thread"}}}),
        json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"proposal","type":"plan","text":"# Changes"}}}),
        json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"reply","type":"agentMessage","text":"Ready when you are.","phase":"final_answer"}}}),
    ] {
        for event in parser.parse(&frame) {
            app.receive(run, &event).unwrap();
        }
    }
    let before = project_display_rows(&app.timeline, app.view.as_ref());
    let proposal = before
        .iter()
        .position(|row| matches!(row, DisplayRow::Plan { .. }))
        .unwrap();
    let mut review = request(InteractionBody::Permission {
        tool: Some("planReview".into()),
        call: None,
        files: vec![],
        input: Some(json!({"plan": "# Changes"})),
        description: None,
        choices: vec![],
    });
    review.followup = Some(FollowupTarget {
        binding: SessionBinding {
            harness: HarnessId::Codex,
            remote_id: "thread".into(),
        },
        item_id: "proposal".into(),
        introduction: None,
    });
    app.receive(
        run,
        &AgentEvent::Normalized(Box::new(NormalizedEvent {
            scope: Scope {
                session_id: Some("thread".into()),
                turn_id: Some("turn".into()),
                item_id: Some("proposal".into()),
                ..Scope::default()
            },
            change: Change::Interaction(review),
        })),
    )
    .unwrap();
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )
    .unwrap();
    let after = project_display_rows(&app.timeline, app.view.as_ref());
    assert_eq!(
        after[proposal],
        DisplayRow::Interaction {
            run_id: run,
            index: 0,
            tool: None
        }
    );
    assert_eq!(
        after
            .iter()
            .filter(|row| matches!(row, DisplayRow::Interaction { .. }))
            .count(),
        1
    );
    assert!(
        after
            .iter()
            .all(|row| !matches!(row, DisplayRow::Plan { .. }))
    );
}

#[test]
fn item_and_thread_acknowledgements_show_one_compaction_with_its_summary() {
    use fastvibe_app::controller::Controller;
    use fastvibe_core::harness::registry::HarnessRegistry;
    let repo = Repository::memory().unwrap();
    let project = repo.add_project(std::env::temp_dir()).unwrap();
    let session = repo.create_session(project).unwrap();
    let run = repo.prepare(session, "work").unwrap().run_id;
    let mut app = Controller::new(repo, HarnessRegistry::default()).unwrap();
    let mut parser = CodexParser::default();
    for frame in [
        json!({"method":"item/started","params":{"threadId":"t","turnId":"turn","item":{"id":"c1","type":"contextCompaction"}}}),
        json!({"method":"item/completed","params":{"threadId":"t","turnId":"turn","item":{"id":"c1","type":"contextCompaction"}}}),
        json!({"method":"thread/compacted","params":{"threadId":"t","turnId":"turn","summary":"First summary"}}),
        json!({"method":"item/completed","params":{"threadId":"t","turnId":"turn","item":{"id":"c2","type":"contextCompaction"}}}),
    ] {
        for event in parser.parse(&frame) {
            app.receive(run, &event).unwrap();
        }
    }
    let rows = project_display_rows(&app.timeline, app.view.as_ref());
    let indices: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            DisplayRow::Compaction { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(indices, [2, 3]);
    assert_eq!(
        app.view.as_ref().unwrap().runs[0].view.compactions[0]
            .value
            .state,
        TaskState::Running
    );
    assert_eq!(
        app.view.unwrap().runs[0].view.compactions[indices[0]]
            .value
            .summary
            .as_deref(),
        Some("First summary")
    );
}

#[test]
fn a_failed_claude_compaction_keeps_one_expandable_event_after_interleaved_text() {
    use fastvibe_app::controller::Controller;
    use fastvibe_core::harness::registry::HarnessRegistry;
    let repo = Repository::memory().unwrap();
    let project = repo.add_project(std::env::temp_dir()).unwrap();
    let session = repo.create_session(project).unwrap();
    repo.selection(
        session,
        HarnessId::ClaudeCode,
        "default".into(),
        fastvibe_core::ReasoningLevel::Default,
    )
    .unwrap();
    let run = repo.prepare(session, "work").unwrap().run_id;
    let mut app = Controller::new(repo, HarnessRegistry::default()).unwrap();
    let mut parser = ClaudeParser::default();
    for frame in [
        json!({"type":"system","subtype":"status","status":"compacting","session_id":"s"}),
        json!({"type":"assistant","session_id":"s","message":{"id":"m","content":[{"type":"text","text":"Working"}]}}),
        json!({"type":"system","subtype":"status","status":null,"compact_result":"failed","compact_error":"Window unavailable","session_id":"s"}),
    ] {
        for event in parser.parse(&frame) {
            app.receive(run, &event).unwrap();
        }
    }
    let rows = project_display_rows(&app.timeline, app.view.as_ref());
    let indices: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            DisplayRow::Compaction { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(indices, [1]);
    let details = &app.view.as_ref().unwrap().runs[0].view.compactions[indices[0]].value;
    assert_eq!(details.state, TaskState::Failed);
    assert_eq!(details.error.as_deref(), Some("Window unavailable"));
    let state = &app.view.as_ref().unwrap().runs[0].view;
    let notices = rows
        .iter()
        .filter_map(|r| match r {
            DisplayRow::Notice { index, .. } => Some(&state.notices[*index]),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        !notices.iter().any(|n| n.value.text == "Window unavailable"),
        "{notices:?}"
    );
}

#[test]
fn sdk_tool_output_and_duplicate_final_errors_get_semantic_rows() {
    use fastvibe_core::{
        harness::{ContentKind, HarnessId, NoticeLevel, RunState},
        repository::{RunView, SessionView, ViewCursor},
    };
    let run_id = uuid::Uuid::new_v4();
    let mut state = ViewState::default();
    for change in [
        Change::TextDelta {
            id: "log".into(),
            role: fastvibe_core::Role::Tool,
            kind: ContentKind::Tool,
            text: "output".into(),
        },
        Change::Notice {
            retry: None,
            level: NoticeLevel::Error,
            text: "disk full".into(),
        },
        Change::Settled {
            state: RunState::Failed,
            error: Some("disk full".into()),
        },
    ] {
        state.apply(&NormalizedEvent::root(change));
    }
    let mut child = NormalizedEvent::root(Change::Notice {
        retry: None,
        level: NoticeLevel::Error,
        text: "disk full".into(),
    });
    child.scope.parent_tool_use_id = Some("background".into());
    state.apply(&child);
    let view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 3,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            run_id,
            harness: HarnessId::Codex,
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            view: state,
        }],
    };
    let timeline = [
        (RowKind::Message, 0),
        (RowKind::Notice, 0),
        (RowKind::Notice, 1),
        (RowKind::RunStatus, 0),
    ]
    .map(|(kind, index)| TimelineEntry {
        run_id,
        kind,
        index,
    });
    assert_eq!(
        project_display_rows(&timeline, Some(&view)),
        [
            DisplayRow::StepGroup {
                run_id,
                items: vec![StepItem::ToolOutput { run_id, index: 0 }]
            },
            DisplayRow::Notice { run_id, index: 1 },
            DisplayRow::Error { run_id }
        ]
    );
}

#[test]
fn reported_reviews_keep_multifile_patches_and_exclude_unsuccessful_edits() {
    use fastvibe_core::harness::ToolStatus;
    let mut state = ViewState::default();
    let mut failed = ToolView::new("tool".into());
    failed.status = ToolStatus::Failed;
    failed.files.push(FileChange {
        path: "untouched".into(),
        old_path: None,
        kind: FileChangeKind::Add,
        diff: None,
        before: None,
        after: Some("proposal".into()),
    });
    state.apply(&NormalizedEvent::root(Change::Tool(Box::new(failed))));
    let patch = "diff --git a/a b/a\n--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n--- not a path\ndiff --git a/old name b/new name\nsimilarity index 100%\nrename from old name\nrename to new name\n";
    state.apply(&NormalizedEvent::root(Change::Diff {
        id: "turn".into(),
        diff: patch.into(),
        files: vec![],
    }));
    let files = reviewed_files(&state);
    assert_eq!(
        files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["a", "new name"]
    );
    assert_eq!(files[0].changes[0].kind, FileChangeKind::Delete);
    assert_eq!(files[1].changes[0].old_path.as_deref(), Some("old name"));
    assert_eq!(
        files
            .iter()
            .filter_map(|f| f.changes[0].diff.as_deref())
            .collect::<String>(),
        patch
    );
}

#[test]
fn activity_previews_show_reply_text_and_keep_opaque_payloads_in_the_original_record() {
    use fastvibe_core::harness::protocol::ProtocolEvent;
    let codex = ProtocolEvent::codex(
        &json!({"method":"item/agentMessage/delta","params":{"threadId":"private-id","delta":"你好"}}),
    );
    let claude = ProtocolEvent::claude(
        &json!({"type":"stream_event","session_id":"private-id","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"你好"}}}),
    );
    for frame in [codex, claude] {
        assert_eq!(
            event_summary(&AgentEvent::Protocol(frame)).as_deref(),
            Some("你好")
        );
    }
    let opaque = ProtocolEvent::claude(
        &json!({"type":"stream_event","session_id":"private-id","event":{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"opaque"}}}),
    );
    assert_eq!(event_summary(&AgentEvent::Protocol(opaque)), None);
    let long = AgentEvent::Notice {
        retry: None,
        level: NoticeLevel::Warning,
        text: "界".repeat(5000),
    };
    let short = event_summary(&long).unwrap();
    assert_eq!(short.chars().count(), 361);
    assert!(short.ends_with('…'));
}

#[test]
fn background_task_deliveries_keep_their_activity_without_becoming_chat_messages() {
    use fastvibe_core::harness::{ClaudeParser, model::Change};
    let task = "<task-notification><task-id>private-id</task-id><summary>Build finished</summary></task-notification>";
    let mut parser = ClaudeParser::default();
    for content in [
        json!(task),
        json!([{"type":"text","text":task},
        {"type":"tool_result","tool_use_id":"build","content":"success"}]),
    ] {
        let mixed = content.is_array();
        let frame = json!({"type":"user","isReplay":true,"origin":{"kind":"task-notification"},"message":{"content":content}});
        let events = parser.parse(&frame);
        assert_eq!(event_label(&events[0]), "任务更新");
        assert_eq!(event_summary(&events[0]).as_deref(), Some("Build finished"));
        assert!(matches!(&events[0], AgentEvent::Protocol(w) if w.payload == frame));
        assert!(!events.iter().any(
            |e| matches!(e, AgentEvent::Normalized(n) if matches!(n.change, Change::Message(_)))
        ));
        assert_eq!(mixed, events.iter().any(|e| matches!(e, AgentEvent::Normalized(n) if matches!(&n.change, Change::Tool(t) if t.id == "build"))));
    }
    let prompt = parser.parse(&json!({"type":"user","message":{"content":task}}));
    assert_eq!(event_label(&prompt[0]), "消息已更新");
    assert_eq!(event_summary(&prompt[0]).as_deref(), Some(task));
    let result = parser.parse(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"build","content":"done"}]}}));
    assert_eq!(event_label(&result[0]), "工具执行更新");
}

#[test]
fn lifecycle_bookkeeping_does_not_surround_ordinary_replies_but_hook_results_are_visible() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    let id = uuid::Uuid::new_v4();
    let mut state = ViewState::default();
    let mut timeline = vec![];
    for (index, (name, status, detail)) in [
        ("sessionStart", TaskState::Completed, None),
        ("userPromptSubmit", TaskState::Running, Some(" ")),
        ("stop", TaskState::Completed, None),
        ("lint", TaskState::Failed, None),
        ("format", TaskState::Completed, Some("updated two files")),
    ]
    .into_iter()
    .enumerate()
    {
        state.apply(&NormalizedEvent::root(Change::Activity(Activity {
            id: index.to_string(),
            kind: "hook".into(),
            title: name.into(),
            state: status,
            detail: detail.map(str::to_owned),
            progress: Some(Progress {
                elapsed_ms: Some(4),
                ..Default::default()
            }),
        })));
        timeline.push(TimelineEntry {
            run_id: id,
            kind: RowKind::Activity,
            index,
        });
    }
    let view = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::nil(),
            sequence: 5,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id: id,
            harness: HarnessId::Codex,
            view: state,
        }],
    };
    assert_eq!(view.runs[0].view.activities.len(), 5);
    assert_eq!(
        project_display_rows(&timeline, Some(&view)),
        [DisplayRow::StepGroup {
            run_id: id,
            items: vec![
                StepItem::Activity {
                    run_id: id,
                    index: 3
                },
                StepItem::Activity {
                    run_id: id,
                    index: 4
                }
            ]
        }]
    );
}

#[test]
fn waiting_shortcuts_and_jump_share_transcript_order_including_non_permission_cards() {
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    use uuid::Uuid;
    let run_id = Uuid::new_v4();
    let permission = request(InteractionBody::Dialog { choices: vec![] });
    let question = Interaction {
        id: "ask".into(),
        ..request(InteractionBody::Questions(vec![]))
    };
    let mut view = SessionView {
        cursor: ViewCursor {
            session_id: Uuid::new_v4(),
            sequence: 0,
        },
        runs: vec![RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id,
            harness: HarnessId::Codex,
            view: ViewState {
                interactions: [permission, question]
                    .map(|value| Scoped {
                        scope: Scope::default(),
                        value,
                    })
                    .into(),
                ..Default::default()
            },
        }],
    };
    let rows = [
        DisplayRow::LiveTurn { run_id },
        DisplayRow::Interaction {
            run_id,
            index: 1,
            tool: None,
        },
        DisplayRow::Interaction {
            run_id,
            index: 0,
            tool: None,
        },
    ];
    let (row, _, first) = first_waiting_row(&rows, &view).unwrap();
    assert_eq!((row, first.id.as_str()), (1, "ask"));
    view.runs[0].view.interactions[1].value.state = InteractionState::Resolved;
    assert_eq!(first_waiting_row(&rows, &view).unwrap().0, 2);
    view.runs[0].view.interactions[0].value.state = InteractionState::Cancelled;
    assert!(first_waiting_row(&rows, &view).is_none());
}

#[test]
fn web_actions_have_the_same_targets_on_both_adapters_and_in_older_records() {
    let url = "https://example.com/notes";
    for (action, name, input, kind, label) in [
        (
            json!({"type":"openPage","url":url}),
            "WebFetch",
            json!({"url":url}),
            ToolKind::Fetch,
            format!("读取网页 · {url}"),
        ),
        (
            json!({"type":"findInPage","url":url,"pattern":"term"}),
            "WebFetch",
            json!({"url":url,"pattern":"term"}),
            ToolKind::Fetch,
            format!("读取网页 · {url}"),
        ),
        (
            json!({"type":"search","query":"notes"}),
            "WebSearch",
            json!({"query":"notes"}),
            ToolKind::Search,
            "搜索 · notes".into(),
        ),
    ] {
        let item = json!({"type":"webSearch","id":"read","action":action});
        let mut state = ViewState::default();
        for events in [
            CodexParser::default().parse(&json!({"method":"item/started","params":{"threadId":"one","item":item}})),
            ClaudeParser::default().parse(&json!({"type":"assistant","session_id":"two","message":{"id":"a","content":[{"type":"tool_use","id":"read","name":name,"input":input}]}})),
        ] {
            for event in events {
                if let AgentEvent::Normalized(change) = event {
                    state.apply(&change);
                }
            }
        }
        assert_eq!(state.tools.len(), 2);
        for entry in &state.tools {
            let tool = &entry.value;
            assert_eq!(tool.kind, kind);
            assert_eq!(tool_summary(tool), label);
            let details: serde_json::Value =
                serde_json::from_str(&tool_input_preview(tool).unwrap()).unwrap();
            assert_eq!(details, input);

            let legacy = ToolView {
                kind: ToolKind::Search,
                ..tool.clone()
            };
            assert_eq!(effective_tool_kind(&legacy), kind);
            assert_eq!(tool_summary(&legacy), label);
        }
    }
}

#[test]
fn mcp_failures_share_one_readable_result_across_live_and_saved_messages() {
    use tool_output::{ResultPart, result_parts};

    let message = "无法读取 **笔记**";
    let error = json!({"message":message, "code":-32603});
    let mut claude = ClaudeParser::default();
    let mut state = ViewState::default();
    for events in [
        parse_codex(
            &json!({"method":"item/completed","params":{"threadId":"one","item":{
            "type":"mcpToolCall","id":"call","server":"docs","tool":"lookup",
            "status":"failed","result":null,"error":error}}}),
        ),
        claude.parse(
            &json!({"type":"assistant","session_id":"two","message":{"id":"m","content":[
            {"type":"tool_use","id":"call","name":"mcp__docs__lookup","input":{}}]}}),
        ),
        claude.parse(
            &json!({"type":"user","session_id":"two","message":{"content":[
            {"type":"tool_result","tool_use_id":"call","is_error":true,
             "content":[{"type":"text","text":message}]}]}}),
        ),
    ] {
        for event in events {
            if let AgentEvent::Normalized(event) = event {
                state.apply(&event);
            }
        }
    }
    assert_eq!(state.tools.len(), 2);
    for entry in &state.tools {
        assert_eq!(entry.value.display_status(), ToolStatus::Failed);
        assert!(matches!(result_parts(&entry.value).as_slice(),
            [ResultPart::Block(_, ContentBlock::Text { text, .. })] if text == message));
    }

    let mut saved = state.tools[0].value.clone();
    saved.error = Some(error.to_string());
    saved.output = vec![ContentBlock::text("partial output")];
    assert!(matches!(result_parts(&saved).as_slice(),
        [ResultPart::Block(0, _), ResultPart::Failure(text)] if text == message));
    saved.output.push(ContentBlock::text(message));
    assert_eq!(result_parts(&saved).len(), 2);
}

#[test]
fn separated_edits_keep_unchanged_lines_out_of_diff_counts_and_preserve_hunk_positions() {
    let before = (1..=20).map(|n| format!("line {n}\n")).collect::<String>();
    let after = before
        .replace("line 2\n", "two\n")
        .replace("line 19\n", "nineteen\nextra\n");
    let file = FileChange {
        path: "sample".into(),
        old_path: None,
        kind: FileChangeKind::Update,
        diff: None,
        before: Some(before.clone()),
        after: Some(after.clone()),
    };
    let rows = parse_unified_diff(&synthesize_edit_diff(&before, &after));
    assert_eq!(diff_stats(&rows), (3, 2));
    assert_eq!(file_change_counts(&file), Some((3, 2)));
    assert_eq!(
        rows.iter().filter(|r| r.kind == DiffLineKind::Hunk).count(),
        2
    );
    assert_eq!(
        rows.iter().find(|l| l.text == "nineteen").unwrap().new_line,
        Some(19)
    );
    assert!(!rows.iter().any(|l| l.text == "line 10"));
    assert!(synthesize_edit_diff(&before, &before).is_empty());
    assert_eq!(
        diff_stats(&parse_unified_diff(&synthesize_edit_diff("tail", "tail\n"))),
        (1, 1)
    );
    assert_eq!(
        file_change_counts(&FileChange {
            before: None,
            ..file
        }),
        None
    );
}

#[test]
fn binary_and_mode_only_git_sections_keep_their_real_names() {
    let patch = concat!(
        "diff --git \"a/\\346\\226\\207.png\" \"b/\\346\\226\\207.png\"\n",
        "new file mode 100644\nBinary files /dev/null and b/file differ\n",
        "diff --git a/has space/file name b/has space/file name\nold mode 100644\nnew mode 100755\n"
    );
    let mut view = ViewState::default();
    view.apply(&NormalizedEvent::root(Change::Diff {
        id: "change".into(),
        diff: patch.into(),
        files: vec![],
    }));
    let files = reviewed_files(&view);
    assert_eq!(
        files.iter().map(|v| v.path.as_str()).collect::<Vec<_>>(),
        ["文.png", "has space/file name"]
    );
    assert_eq!(files[0].changes[0].kind, FileChangeKind::Add);
    assert_eq!(files[0].counts(), None);
    assert_eq!(files[1].counts(), Some((0, 0)));
}

#[test]
fn approval_previews_preserve_command_boundaries_and_scopes_and_group_edit_fragments() {
    use std::path::Path;
    let make = |harness, method: &str, params| {
        HarnessRequest {
            harness,
            kind: RequestKind::Permission,
            method: method.into(),
            request_id: "1".into(),
            wire_id: json!(1),
            params,
        }
        .interaction()
    };
    let shell = "printf 'one two'\nprintf three";
    for request in [
        make(
            HarnessId::Codex,
            "item/commandExecution/requestApproval",
            json!({"command":shell,"cwd":"/repo","reason":"Show output","additionalPermissions":{"fileSystem":{"read":["/other"]}}}),
        ),
        make(
            HarnessId::ClaudeCode,
            "can_use_tool",
            json!({"tool_name":"Bash","input":{"command":shell,"cwd":"/repo","description":"Show output","timeout":1000}}),
        ),
    ] {
        let card = PermissionCard::new(&request, None).unwrap();
        assert_eq!(card.summary(), "执行命令 · printf 'one two'");
        assert_eq!(card.reason, Some("Show output"));
        assert_eq!(
            card.preview,
            Some(PermissionPreview::Command {
                command: shell.into(),
                cwd: Some("/repo".into())
            })
        );
        let extra: serde_json::Value =
            serde_json::from_str(card.extra.as_deref().unwrap()).unwrap();
        assert!(extra.get("command").is_none());
        if extra.get("additionalPermissions").is_some() {
            assert_eq!(card.access, ["读取 /other"]);
        } else {
            assert_eq!(extra, json!({"timeout":1000}));
        }
    }
    let request = make(
        HarnessId::Codex,
        "execCommandApproval",
        json!({"command":["git","show","two words"],"cwd":"/repo"}),
    );
    let card = PermissionCard::new(&request, None).unwrap();
    let Some(PermissionPreview::Command { command, .. }) = card.preview else {
        panic!()
    };
    assert_eq!(
        shlex::split(&command).unwrap(),
        ["git", "show", "two words"]
    );
    let edits = make(
        HarnessId::ClaudeCode,
        "can_use_tool",
        json!({"tool_name":"MultiEdit","input":{"file_path":"/repo/lib.rs","edits":[
            {"old_string":"one","new_string":"two"}, {"old_string":"three","new_string":"four","replace_all":true}
        ]}}),
    );
    let card = PermissionCard::new(&edits, Some(Path::new("/repo"))).unwrap();
    assert_eq!(card.files.len(), 2);
    assert_eq!(card.paths.len(), 1);
    assert_eq!(card.paths[0].label, "lib.rs");
    assert_eq!(card.paths[0].counts, None);
    assert_eq!(card.access, ["替换全部匹配项"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&card.extra.unwrap()).unwrap(),
        json!({"edits":[{},{"replace_all":true}]})
    );
    let write = make(
        HarnessId::ClaudeCode,
        "can_use_tool",
        json!({"tool_name":"Write","input":{"file_path":"/existing","content":"new\n"}}),
    );
    let card = PermissionCard::new(&write, None).unwrap();
    assert_eq!(card.files[0].after.as_deref(), Some("new\n"));
    assert_eq!(card.paths[0].counts, None);
}
