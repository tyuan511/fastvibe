use fastvibe_core::{
    harness::{model::*, *},
    repository::*,
    session::{ReasoningLevel, Role},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
fn fixture() -> (Repository, uuid::Uuid) {
    let r = Repository::memory().unwrap();
    let p = r.add_project(std::env::temp_dir()).unwrap();
    let s = r.create_session(p).unwrap();
    (r, s)
}
fn apply(r: &Repository, run: uuid::Uuid, events: Vec<AgentEvent>) {
    for e in events {
        r.apply(run, &e).unwrap();
    }
}
fn update(change: Change) -> AgentEvent {
    AgentEvent::Normalized(Box::new(NormalizedEvent::root(change)))
}
fn message(id: &str, text: &str) -> MessageView {
    MessageView {
        phase: None,
        id: id.into(),
        role: Role::Assistant,
        blocks: vec![ContentBlock::text(text)],
        state: RunState::Completed,
        final_: true,
    }
}
fn codex(method: &str, params: Value) -> Value {
    json!({"method":method,"params":params})
}
fn stream(event: Value, parent: Option<&str>) -> Value {
    json!({"type":"stream_event","session_id":"s","parent_tool_use_id":parent,"event":event})
}
fn views(events: Vec<AgentEvent>, state: &mut ViewState) {
    for e in events {
        if let AgentEvent::Normalized(e) = e {
            state.apply(&e);
        }
    }
}

#[test]
fn classified_commands_and_native_tools_share_a_display_kind_and_keep_the_command() {
    let mut codex_parser = CodexParser::default();
    let mut claude = ClaudeParser::default();
    let mut state = ViewState::default();
    for (name, command, action, input, kind) in [
        (
            "Read",
            "cat notes",
            json!({"type":"read","name":"notes","path":"notes"}),
            json!({"file_path":"notes"}),
            ToolKind::Read,
        ),
        (
            "Grep",
            "rg chapter notes",
            json!({"type":"search","query":"chapter","path":"notes"}),
            json!({"pattern":"chapter","path":"notes"}),
            ToolKind::Search,
        ),
        (
            "LS",
            "ls docs",
            json!({"type":"listFiles","path":"docs"}),
            json!({"path":"docs"}),
            ToolKind::ListFiles,
        ),
    ] {
        let item = json!({"type":"commandExecution","id":name,"command":command,
            "commandActions":[action],"aggregatedOutput":"result","status":"completed"});
        views(
            codex_parser.parse(&codex(
                "item/completed",
                json!({"threadId":"a","item":item}),
            )),
            &mut state,
        );
        views(
            claude.parse(
                &json!({"type":"assistant","session_id":"b","message":{"id":name,
            "content":[{"type":"tool_use","id":name,"name":name,"input":input}]}}),
            ),
            &mut state,
        );
        let tools = &state.tools[state.tools.len() - 2..];
        assert_eq!(tools[0].value.kind, kind);
        assert_eq!(tools[1].value.kind, kind);
        assert_eq!(tools[0].value.command.as_deref(), Some(command));
        assert_eq!(tools[0].value.combined_output.as_deref(), Some("result"));
    }
}

#[test]
fn sparse_codex_completion_keeps_the_classified_call_and_reported_clock() {
    let mut parser = CodexParser::default();
    let mut view = ViewState::default();
    for (name, item) in [
        (
            "item/started",
            json!({"id":"t","type":"commandExecution","cwd":"/repo","command":"cat a","startedAtMs":100,
            "commandActions":[{"type":"read","path":"/repo/a"}]}),
        ),
        (
            "item/completed",
            json!({"id":"t","type":"commandExecution","exitCode":0, "completedAtMs":325,"status":"completed"}),
        ),
    ] {
        views(
            parser.parse(&codex(name, json!({"threadId":"main","item":item}))),
            &mut view,
        );
    }
    let tool = &view.tools[0].value;
    assert_eq!(tool.kind, ToolKind::Read);
    assert_eq!(tool.input, Some(json!({"file_path":"/repo/a"})));
    assert_eq!(tool.command.as_deref(), Some("cat a"));
    assert_eq!(tool.cwd.as_deref(), Some("/repo"));
    assert_eq!(tool.reported_duration(), Some(225));
    assert_eq!(tool.display_status(), ToolStatus::Completed);
}

#[test]
fn native_citations_search_results_and_function_output_keep_their_content() {
    let mut p = CodexParser::default();
    let mut state = ViewState::default();
    for item in [
        json!({"type":"agentMessage","id":"answer","text":"Summary","phase":"final_answer",
            "memoryCitation":{"entries":[{"path":"notes.md","lineStart":4,"lineEnd":8,"note":"Scope"}]}}),
        json!({"type":"webSearch","id":"lookup","query":"rust","results":[{"url":"https://rust-lang.org","title":"Rust","snippet":"Rust language"}]}),
        json!({"type":"functionCallOutput","id":"tool","output":[{"type":"input_text","text":"hello"}]}),
    ] {
        views(
            p.parse(&codex("item/completed", json!({"item":item}))),
            &mut state,
        );
    }
    let quoted = |blocks: &[ContentBlock], expected_title: &str| {
        assert!(
            matches!(blocks, [ContentBlock::Text {citations, ..}] if citations[0].title.as_deref() == Some(expected_title))
        );
    };
    quoted(&state.messages[0].value.blocks, "notes.md:4–8");
    quoted(&state.tools[0].value.output, "Rust");
    assert_eq!(state.tools[1].value.output, [ContentBlock::text("hello")]);
}
#[test]
fn command_details_and_file_diff_are_typed_without_cli_json() {
    let mut p = CodexParser::default();
    let mut v = ViewState::default();
    views(p.parse(&codex("item/started",json!({"threadId":"s","item":{"id":"cmd","type":"commandExecution","command":"pwd","cwd":"/tmp","processId":"p","startedAtMs":10}}))),&mut v);
    views(
        p.parse(&codex(
            "item/commandExecution/outputDelta",
            json!({"threadId":"s","itemId":"cmd","delta":"/tmp\n"}),
        )),
        &mut v,
    );
    views(p.parse(&codex("item/completed",json!({"threadId":"s","item":{"id":"cmd","type":"commandExecution","command":"pwd","cwd":"/tmp","processId":"p","exitCode":0,"durationMs":40,"startedAtMs":10,"completedAtMs":50,"aggregatedOutput":"/tmp\n","status":"completed"}}))),&mut v);
    let t = &v.tools[0].value;
    assert_eq!(t.kind, ToolKind::Command);
    assert_eq!(t.exit_code, Some(0));
    assert_eq!(t.duration_ms, Some(40));
    assert_eq!(t.cwd.as_deref(), Some("/tmp"));
    assert_eq!(t.combined_output.as_deref(), Some("/tmp\n"));
    assert_eq!(t.input.as_ref().unwrap()["command"], "pwd");
    views(p.parse(&codex("item/completed",json!({"threadId":"s","item":{"id":"edit","type":"fileChange","status":"completed","changes":[{"path":"old.rs","kind":{"type":"update","move_path":"new.rs"},"diff":"-old\n+new"}]}}))),&mut v);
    let file = &v.tools[1].value.files[0];
    assert_eq!(file.kind, FileChangeKind::Move);
    assert_eq!(file.path, "new.rs");
    assert_eq!(file.old_path.as_deref(), Some("old.rs"));
    assert_eq!(file.diff.as_deref(), Some("-old\n+new"));
}
#[test]
fn claude_tool_result_preserves_arguments_and_structured_media() {
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    views(p.parse(&json!({"type":"assistant","session_id":"s","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"pwd"}}]}})),&mut v);
    views(p.parse(&json!({"type":"user","session_id":"s","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":[{"type":"text","text":"ok"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"abc"}}]}]},"tool_use_result":{"stdout":"ok","stderr":"warning","exitCode":0,"durationMs":120}})),&mut v);
    let t = &v.tools[0].value;
    assert_eq!(t.input.as_ref().unwrap()["command"], "pwd");
    assert_eq!(t.stdout.as_deref(), Some("ok"));
    assert_eq!(t.stderr.as_deref(), Some("warning"));
    assert_eq!(t.exit_code, Some(0));
    assert!(
        matches!(&t.output[1],ContentBlock::Image(Resource{source:ResourceSource::Inline{media_type,data},..}) if media_type=="image/png"&&data.as_ref()=="abc")
    );
}
#[test]
fn claude_edit_models_before_and_after_without_claiming_file_creation() {
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    views(p.parse(&json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"e","name":"Edit","input":{"file_path":"a.rs","old_string":"old","new_string":"new"}}]}})),&mut v);
    let f = &v.tools[0].value.files[0];
    assert_eq!(f.before.as_deref(), Some("old"));
    assert_eq!(f.after.as_deref(), Some("new"));
    assert_eq!(f.kind, FileChangeKind::Update);
}
#[test]
fn content_blocks_preserve_citations_thinking_and_attachments() {
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    views(p.parse(&json!({"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"answer","citations":[{"type":"web_search_result_location","url":"https://example.org","title":"Source","cited_text":"quote"}]},{"type":"thinking","thinking":"reason","signature":"sig"},{"type":"document","title":"doc","source":{"type":"url","url":"https://example.org/a.pdf"}},{"type":"redacted_thinking","data":"opaque"}]}})),&mut v);
    assert!(
        matches!(&v.messages[0].value.blocks[0],ContentBlock::Text{citations,..} if citations[0].url.as_deref()==Some("https://example.org"))
    );
    assert!(
        matches!(&v.messages[1].value.blocks[0],ContentBlock::Thinking{signature:Some(s),..} if s=="sig")
    );
    assert!(matches!(
        &v.messages[2].value.blocks[0],
        ContentBlock::File(Resource {
            source: ResourceSource::Url(_),
            ..
        })
    ));
    assert!(
        matches!(&v.messages[3].value.blocks[0],ContentBlock::RedactedThinking{data} if data=="opaque")
    );
}
#[test]
fn subagent_content_and_tasks_have_independent_owners_and_parent_links() {
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    for (parent, text) in [(None, "root"), (Some("agent-tool"), "child")] {
        views(
            p.parse(&stream(
                json!({"type":"message_start","message":{"id":"same"}}),
                parent,
            )),
            &mut v,
        );
        views(p.parse(&stream(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}}),parent)),&mut v);
        views(
            p.parse(&stream(
                json!({"type":"content_block_stop","index":0}),
                parent,
            )),
            &mut v,
        );
    }
    assert_eq!(v.messages.len(), 2);
    assert_eq!(v.messages[0].value.blocks, vec![ContentBlock::text("root")]);
    assert_eq!(
        v.messages[1].value.blocks,
        vec![ContentBlock::text("child")]
    );
    assert_eq!(
        v.messages[1].scope.parent_tool_use_id.as_deref(),
        Some("agent-tool")
    );
    for frame in [
        json!({"type":"system","subtype":"task_started","task_id":"a","parent_task_id":"p","tool_use_id":"agent-tool","description":"Inspect","is_backgrounded":true}),
        json!({"type":"system","subtype":"task_progress","task_id":"a","summary":"Reading","usage":{"total_tokens":100,"duration_ms":30}}),
        json!({"type":"system","subtype":"task_notification","task_id":"a","status":"completed","summary":"Done","output_file":"out.txt"}),
    ] {
        views(p.parse(&frame), &mut v);
    }
    let task = &v.tasks[0].value;
    assert_eq!(task.state, TaskState::Completed);
    assert_eq!(task.parent_id.as_deref(), Some("p"));
    assert_eq!(task.tool_id.as_deref(), Some("agent-tool"));
    assert_eq!(task.usage.as_ref().unwrap().total, Some(100));
    assert_eq!(task.summary.as_deref(), Some("Done"));
}
#[test]
fn codex_child_tools_do_not_inherit_root_output_with_same_id() {
    let mut p = CodexParser::default();
    let mut v = ViewState::default();
    for (owner, text) in [("root", "r"), ("child", "c")] {
        views(p.parse(&codex("item/started",json!({"threadId":owner,"item":{"id":"tool","type":"commandExecution","command":"pwd"}}))),&mut v);
        views(
            p.parse(&codex(
                "item/commandExecution/outputDelta",
                json!({"threadId":owner,"itemId":"tool","delta":text}),
            )),
            &mut v,
        );
    }
    assert_eq!(v.tools.len(), 2);
    assert_eq!(v.tools[0].value.combined_output.as_deref(), Some("r"));
    assert_eq!(v.tools[1].value.combined_output.as_deref(), Some("c"));
}
#[test]
fn usage_snapshots_keep_scopes_caches_and_model_costs_without_double_counting() {
    let mut c = CodexParser::default();
    let mut v = ViewState::default();
    let frame = codex(
        "thread/tokenUsage/updated",
        json!({"threadId":"s","turnId":"t","tokenUsage":{"total":{"inputTokens":100,"outputTokens":20,"cachedInputTokens":80,"cacheWriteInputTokens":10,"totalTokens":120},"last":{"inputTokens":30,"outputTokens":5},"modelContextWindow":200000}}),
    );
    views(c.parse(&frame), &mut v);
    views(c.parse(&frame), &mut v);
    assert_eq!(v.usage.len(), 2);
    assert_eq!(v.usage[0].value.tokens.cache_read, Some(80));
    assert_eq!(v.usage[0].value.tokens.cache_write, Some(10));
    assert_eq!(v.usage[1].value.scope, UsageScope::LastRequest);
    assert_eq!(v.usage[1].value.context_window, Some(200000));
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    views(p.parse(&stream(json!({"type":"message_start","message":{"id":"m","model":"opus","usage":{"input_tokens":10,"cache_read_input_tokens":20,"output_tokens":1}}}),None)),&mut v);
    views(
        p.parse(&stream(
            json!({"type":"message_delta","usage":{"output_tokens":8}}),
            None,
        )),
        &mut v,
    );
    assert_eq!(v.usage.len(), 1);
    assert_eq!(v.usage[0].value.tokens.input, Some(10));
    assert_eq!(v.usage[0].value.tokens.output, Some(8));
    views(p.parse(&json!({"type":"result","subtype":"success","usage":{"input_tokens":10,"output_tokens":8},"total_cost_usd":0.2,"modelUsage":{"opus":{"inputTokens":10,"outputTokens":8,"cacheReadInputTokens":20,"cacheCreationInputTokens":3,"contextWindow":200000,"maxOutputTokens":32000,"costUSD":0.2}}})),&mut v);
    let model = v
        .usage
        .iter()
        .find(|u| u.value.scope == UsageScope::Model)
        .unwrap();
    assert_eq!(model.value.tokens.cache_read, Some(20));
    assert_eq!(model.value.cost_usd, Some(0.2));
    assert_eq!(model.value.max_output_tokens, Some(32000));
}
#[test]
fn question_and_form_display_models_are_provider_neutral() {
    let codex = HarnessRequest {
        harness: HarnessId::Codex,
        request_id: "1".into(),
        wire_id: json!(1),
        method: "item/tool/requestUserInput".into(),
        kind: RequestKind::Questions,
        params: json!({"questions":[{"id":"q","header":"Pick","question":"Which?","isOther":true,"isSecret":true,"options":[{"label":"A","description":"first"}]}]}),
    };
    let InteractionBody::Questions(q) = codex.interaction().body else {
        panic!()
    };
    assert_eq!(q[0].id, "q");
    assert!(q[0].allow_text && q[0].secret);
    assert_eq!(q[0].options[0].description.as_deref(), Some("first"));
    let form = HarnessRequest {
        harness: HarnessId::ClaudeCode,
        request_id: "f".into(),
        wire_id: json!("f"),
        method: "elicitation".into(),
        kind: RequestKind::Elicitation,
        params: json!({"message":"Details","requested_schema":{"type":"object","required":["count"],"properties":{"count":{"type":"integer","minimum":1,"maximum":5},"flags":{"type":"array","items":{"type":"string","enum":["a","b"]}}}}}),
    };
    let InteractionBody::Form {
        fields, supported, ..
    } = form.interaction().body
    else {
        panic!()
    };
    assert!(supported);
    assert!(
        fields
            .iter()
            .any(|f| f.id == "count" && f.required && f.kind == FieldKind::Integer)
    );
}
#[test]
fn older_plan_records_keep_proposal_items_and_cleared_checklists_distinct() {
    let legacy = |id: &str| -> PlanView {
        serde_json::from_value(
            json!({"id":id,"entries":[],"text":"","explanation":null,"final_":false}),
        )
        .unwrap()
    };
    let scoped = |item_id: &str| Scope {
        item_id: Some(item_id.to_owned()),
        ..Default::default()
    };
    let proposal = legacy("proposal");
    assert!(!proposal.is_checklist(&scoped("proposal")));
    assert!(proposal.timings.is_empty());
    assert!(legacy("turn").is_checklist(&Scope::default()));
    for id in ["todos", "tasks"] {
        assert!(legacy(id).is_checklist(&scoped("tool-use-id")));
        assert!(!legacy(id).is_checklist(&scoped(id)));
    }
}

#[test]
fn snapshot_plus_paginated_changes_equals_fresh_snapshot_and_deduplicates_delivery() {
    let (r, s) = fixture();
    let run = r.prepare(s, "hello").unwrap();
    let mut initial = r.session_view(s).unwrap();
    let mut p = CodexParser::default();
    apply(
        &r,
        run.run_id,
        p.parse(&codex(
            "item/agentMessage/delta",
            json!({"threadId":"t","itemId":"m","delta":"hello"}),
        )),
    );
    apply(
        &r,
        run.run_id,
        p.parse(&codex(
            "item/completed",
            json!({"threadId":"t","item":{"id":"m","type":"agentMessage","text":"hello"}}),
        )),
    );
    apply(&r,run.run_id,p.parse(&codex("turn/plan/updated",json!({"threadId":"t","turnId":"u","explanation":"why","plan":[{"step":"test","status":"completed"}]}))));
    r.apply(
        run.run_id,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )
    .unwrap();
    loop {
        let page = r.session_changes(initial.cursor, 2).unwrap();
        for e in &page.changes {
            assert!(initial.apply(e).unwrap());
            assert!(!initial.apply(e).unwrap());
        }
        assert_eq!(initial.cursor, page.next);
        if !page.has_more {
            break;
        }
    }
    assert_eq!(initial, r.session_view(s).unwrap());
    let state = &initial.runs[0].view;
    assert_eq!(state.messages.len(), 2);
    assert_eq!(state.plans[0].value.explanation.as_deref(), Some("why"));
    let before = initial.cursor;
    r.apply(run.run_id, &update(Change::Message(message("late", "no"))))
        .unwrap();
    assert_eq!(r.session_view(s).unwrap().cursor, before);
    assert!(r.session_changes(before, 0).is_err());
}
#[test]
fn views_isolate_sessions_and_repeated_item_ids_across_runs() {
    let (r, s) = fixture();
    let a = r.prepare(s, "one").unwrap();
    r.apply(a.run_id, &update(Change::Message(message("same", "one"))))
        .unwrap();
    r.apply(
        a.run_id,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )
    .unwrap();
    let b = r.prepare(s, "two").unwrap();
    r.apply(b.run_id, &update(Change::Message(message("same", "two"))))
        .unwrap();
    let view = r.session_view(s).unwrap();
    assert_eq!(view.runs.len(), 2);
    assert_eq!(
        view.runs[0].view.messages[1].value.blocks,
        vec![ContentBlock::text("one")]
    );
    assert_eq!(
        view.runs[1].view.messages[1].value.blocks,
        vec![ContentBlock::text("two")]
    );
    let page = r
        .session_changes(
            ViewCursor {
                session_id: s,
                sequence: 0,
            },
            1,
        )
        .unwrap();
    let mut wrong = SessionView {
        cursor: ViewCursor {
            session_id: uuid::Uuid::new_v4(),
            sequence: 0,
        },
        runs: vec![],
    };
    assert!(wrong.apply(&page.changes[0]).is_err());
}
#[test]
fn reopening_interrupts_pending_interactions_and_replays_recovery_change() {
    let dir = std::env::temp_dir().join(format!("fv-view-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let (s, cursor) = {
        let r = Repository::open(&path).unwrap();
        let p = r.add_project(dir.clone()).unwrap();
        let s = r.create_session(p).unwrap();
        let run = r.prepare(s, "hi").unwrap();
        r.apply(
            run.run_id,
            &update(Change::Interaction(Interaction {
                id: "ask".into(),
                title: "Pick".into(),
                body: InteractionBody::Questions(vec![]),
                followup: None,
                reply: None,
                state: InteractionState::Pending,
            })),
        )
        .unwrap();
        assert_eq!(r.session(s).unwrap().state, RunState::Waiting);
        (s, r.session_view(s).unwrap().cursor)
    };
    let r = Repository::open(&path).unwrap();
    let view = r.session_view(s).unwrap();
    assert_eq!(view.runs[0].view.state, Some(RunState::Interrupted));
    assert_eq!(
        view.runs[0].view.interactions[0].value.state,
        InteractionState::Interrupted
    );
    let changes = r.session_changes(cursor, 100).unwrap();
    assert!(changes.changes.iter().any(|c| matches!(
        c.event.change,
        Change::Settled {
            state: RunState::Interrupted,
            ..
        }
    )));
    drop(r);
    std::fs::remove_dir_all(dir).unwrap();
}
struct MockSdk;
impl Harness for MockSdk {
    fn id(&self) -> HarnessId {
        HarnessId::new("pi-test").unwrap()
    }
    fn run(&self, _: AgentRequest) -> AgentRun {
        AgentRun::spawn(|ctx| async move {
            ctx.emit(NormalizedEvent::root(Change::Interaction(Interaction {
                id: "ask".into(),
                title: "Select".into(),
                body: InteractionBody::Questions(vec![]),
                followup: None,
                reply: None,
                state: InteractionState::Pending,
            })))
            .await?;
            match tokio::time::timeout(Duration::from_secs(5), ctx.commands.recv()).await?? {
                AgentCommand::Interact {
                    request_id,
                    response: InteractionResponse::Answers(_),
                } if request_id == "ask" => {}
                _ => anyhow::bail!("wrong generic response"),
            }
            ctx.emit(NormalizedEvent::root(Change::InteractionResolved {
                id: "ask".into(),
                state: InteractionState::Resolved,
            }))
            .await?;
            ctx.emit(NormalizedEvent::root(Change::Message(message(
                "answer",
                "sdk result",
            ))))
            .await?;
            Ok((RunState::Completed, None))
        })
    }
}
#[test]
fn third_party_sdk_registers_runs_answers_and_persists_without_provider_switches() {
    let mut registry = registry::HarnessRegistry::default();
    registry.register(Arc::new(MockSdk)).unwrap();
    assert!(registry.register(Arc::new(MockSdk)).is_err());
    let id = HarnessId::new("pi-test").unwrap();
    assert_eq!(serde_json::to_string(&id).unwrap(), "\"pi-test\"");
    assert_eq!(
        serde_json::from_str::<HarnessId>("\"opencode\"")
            .unwrap()
            .key(),
        "opencode"
    );
    assert!(HarnessId::new("Bad ID").is_err());
    let (r, s) = fixture();
    r.selection(s, id, "model".into(), ReasoningLevel::Default)
        .unwrap();
    let prepared = r.prepare(s, "go").unwrap();
    let run = registry.get(id).unwrap().run(prepared.request);
    let mut finishes = 0;
    while let Ok(e) = run.events.recv_blocking() {
        r.apply(prepared.run_id, &e).unwrap();
        if matches!(&e,AgentEvent::Normalized(e) if matches!(e.change,Change::Interaction(_))) {
            run.respond(AgentCommand::Interact {
                request_id: "ask".into(),
                response: InteractionResponse::Answers(BTreeMap::new()),
            })
            .unwrap();
        }
        if matches!(e, AgentEvent::Finished { .. }) {
            finishes += 1;
        }
    }
    let view = r.session_view(s).unwrap();
    assert_eq!(view.runs[0].harness, id);
    assert_eq!(view.runs[0].view.state, Some(RunState::Completed));
    assert_eq!(
        view.runs[0].view.interactions[0].value.state,
        InteractionState::Resolved
    );
    assert_eq!(
        view.runs[0].view.messages[1].value.blocks,
        vec![ContentBlock::text("sdk result")]
    );
    assert_eq!(finishes, 1);
    assert_eq!(r.messages(s).unwrap().len(), 2);
    let next = r.prepare(s, "continue").unwrap();
    assert!(next.request.prompt.contains("sdk result"));
}

#[test]
fn streamed_citations_and_signatures_survive_stop_and_final_message() {
    for (kind, initial, delta, final_block) in [
        (
            "text",
            json!({"type":"text","text":"answer"}),
            json!({"type":"citations_delta","citation":{"url":"https://example.org","title":"ref"}}),
            json!({"type":"text","text":"answer"}),
        ),
        (
            "thinking",
            json!({"type":"thinking","thinking":"reason"}),
            json!({"type":"signature_delta","signature":"sig"}),
            json!({"type":"thinking","thinking":"reason"}),
        ),
    ] {
        let mut p = ClaudeParser::default();
        let mut v = ViewState::default();
        views(
            p.parse(&stream(
                json!({"type":"message_start","message":{"id":"m"}}),
                None,
            )),
            &mut v,
        );
        views(
            p.parse(&stream(
                json!({"type":"content_block_start","index":0,"content_block":initial}),
                None,
            )),
            &mut v,
        );
        views(
            p.parse(&stream(
                json!({"type":"content_block_delta","index":0,"delta":delta}),
                None,
            )),
            &mut v,
        );
        views(
            p.parse(&stream(
                json!({"type":"content_block_stop","index":0}),
                None,
            )),
            &mut v,
        );
        views(p.parse(&json!({"type":"assistant","session_id":"s","message":{"id":"m","content":[final_block]}})),&mut v);
        assert_eq!(v.messages.len(), 1);
        match &v.messages[0].value.blocks[0] {
            ContentBlock::Text { citations, .. } if kind == "text" => {
                assert_eq!(citations.len(), 1)
            }
            ContentBlock::Thinking { signature, .. } if kind == "thinking" => {
                assert_eq!(signature.as_deref(), Some("sig"))
            }
            _ => panic!("metadata lost"),
        }
    }
}
#[test]
fn generated_images_distinguish_file_id_inline_data_and_local_path() {
    for (fields, expected) in [
        (
            json!({"fileId":"file-1"}),
            ResourceSource::Id("file-1".into()),
        ),
        (
            json!({"result":"iVBORpayload"}),
            ResourceSource::Inline {
                media_type: "image/png".into(),
                data: "iVBORpayload".into(),
            },
        ),
        (
            json!({"savedPath":"/tmp/image.png","result":"iVBORpayload"}),
            ResourceSource::Path("/tmp/image.png".into()),
        ),
    ] {
        let mut item = json!({"id":"image","type":"imageGeneration","status":"completed"});
        for (k, v) in fields.as_object().unwrap() {
            item[k] = v.clone();
        }
        let mut p = CodexParser::default();
        let mut state = ViewState::default();
        views(
            p.parse(&codex("item/completed", json!({"item":item}))),
            &mut state,
        );
        assert!(
            matches!(&state.tools[0].value.output[0],ContentBlock::Image(r) if r.source==expected)
        );
    }
}
#[test]
fn unfinished_tools_and_multiple_interactions_settle_without_false_success() {
    let mut s = ViewState::default();
    s.apply(&NormalizedEvent::root(Change::Tool(Box::new(
        ToolView::new("t".into()),
    ))));
    for id in ["a", "b"] {
        s.apply(&NormalizedEvent::root(Change::Interaction(Interaction {
            id: id.into(),
            title: id.into(),
            body: InteractionBody::Questions(vec![]),
            followup: None,
            reply: None,
            state: InteractionState::Pending,
        })));
    }
    s.apply(&NormalizedEvent::root(Change::InteractionResolved {
        id: "a".into(),
        state: InteractionState::Resolved,
    }));
    assert_eq!(s.state, Some(RunState::Waiting));
    s.apply(&NormalizedEvent::root(Change::State {
        state: RunState::Running,
        reason: None,
    }));
    assert_eq!(s.state, Some(RunState::Waiting));
    s.apply(&NormalizedEvent::root(Change::Settled {
        state: RunState::Stopped,
        error: None,
    }));
    assert_eq!(s.tools[0].value.status, ToolStatus::Stopped);
    assert_eq!(s.interactions[1].value.state, InteractionState::Interrupted);
}

#[test]
fn claude_task_tools_update_the_plan_only_after_success_and_keep_dependencies() {
    let mut p = ClaudeParser::default();
    let mut v = ViewState::default();
    for frame in [
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"create","name":"TaskCreate","input":{"subject":"old","description":"input"}}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"create","content":"created"}]},"tool_use_result":{"task":{"id":"1","subject":"saved title","description":"saved description"}}}),
        json!({"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"update","name":"TaskUpdate","input":{"taskId":"1","status":"completed","addBlockedBy":["2"],"owner":"agent"}}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"update","is_error":true,"content":"failed"}]},"tool_use_result":{"success":false,"taskId":"1"}}),
    ] {
        views(p.parse(&frame), &mut v);
    }
    assert_eq!(v.tasks[0].value.state, TaskState::Pending);
    assert_eq!(v.plans[0].value.entries[0].content, "saved title");
    views(p.parse(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"update","content":"ok"}]},"tool_use_result":{"success":true,"taskId":"1","statusChange":{"from":"pending","to":"completed"}}})),&mut v);
    assert_eq!(v.tasks[0].value.state, TaskState::Completed);
    assert_eq!(v.tasks[0].value.blocked_by, vec!["2"]);
    assert_eq!(v.tasks[0].value.owner.as_deref(), Some("agent"));
    assert_eq!(v.plans[0].value.entries[0].status, "completed");
}

#[test]
fn custom_driver_cancel_and_panic_each_settle_once() {
    for (run, expected) in [
        (
            AgentRun::spawn(|mut ctx| async move {
                ctx.cancelled().await;
                Ok((RunState::Stopped, None))
            }),
            RunState::Stopped,
        ),
        (
            AgentRun::spawn(|_| async move {
                panic!("test driver panic");
                #[allow(unreachable_code)]
                Ok((RunState::Completed, None))
            }),
            RunState::Failed,
        ),
    ] {
        if expected == RunState::Stopped {
            run.stop();
        }
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    let mut states = vec![];
                    while let Ok(e) = run.events.recv().await {
                        if let AgentEvent::Finished { state, .. } = e {
                            states.push(state);
                        }
                    }
                    states
                })
                .await
                .unwrap()
            });
        assert_eq!(result, vec![expected]);
    }
}

#[test]
fn old_codex_scope_merges_new_deltas_while_child_threads_remain_independent() {
    let old = Scope {
        session_id: Some("thread".into()),
        agent_id: Some("thread".into()),
        ..Default::default()
    };
    let current = Scope {
        session_id: Some("thread".into()),
        ..Default::default()
    };
    let child = Scope {
        session_id: Some("child-thread".into()),
        ..Default::default()
    };
    let mut view = ViewState::default();
    for (scope, text) in [(old, "Hi"), (current, "!"), (child, "Another reply")] {
        view.apply(&NormalizedEvent {
            scope,
            change: Change::TextDelta {
                id: "answer".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: text.into(),
            },
        });
    }
    assert_eq!(view.messages.len(), 2);
    assert_eq!(view.messages[0].value.blocks, [ContentBlock::text("Hi!")]);
    assert_eq!(
        view.messages[1].value.blocks,
        [ContentBlock::text("Another reply")]
    );
}

#[test]
fn unknown_events_survive_pagination_and_stay_in_their_own_session() {
    let repo = Repository::memory().unwrap();
    let project = repo.add_project(std::env::temp_dir()).unwrap();
    let first = repo.create_session(project).unwrap();
    let second = repo.create_session(project).unwrap();
    let first_run = repo.prepare(first, "one").unwrap().run_id;
    let second_run = repo.prepare(second, "two").unwrap().run_id;
    let frame = |n| json!({"method":"future/extension","params":{"unrecognized":{"number":n}}});
    let mut parser = CodexParser::default();
    for (run, n) in [
        (first_run, 1),
        (second_run, 99),
        (first_run, 2),
        (first_run, 3),
    ] {
        apply(&repo, run, parser.parse(&frame(n)));
    }
    let newest = repo.recorded_events(first, 0, i64::MAX, 2).unwrap();
    let cursor = newest.last().unwrap().sequence;
    apply(&repo, first_run, parser.parse(&frame(4)));
    let older = repo.recorded_events(first, 0, cursor, 2).unwrap();
    let updates = repo
        .recorded_events(first, newest[0].sequence, i64::MAX, 2)
        .unwrap();
    let payloads: Vec<_> = updates
        .iter()
        .chain(&newest)
        .chain(&older)
        .map(|r| match &r.event {
            AgentEvent::Protocol(w) => w.payload.clone(),
            e => panic!("unexpected record {e:?}"),
        })
        .collect();
    assert_eq!(payloads, [frame(4), frame(3), frame(2), frame(1)]);
    assert_eq!(
        repo.session_view(first).unwrap().runs[0]
            .view
            .messages
            .len(),
        1
    );
}

#[test]
fn standalone_events_project_messages_tools_plans_and_interactions_once() {
    let (repo, session) = fixture();
    let run = repo.prepare(session, "hello").unwrap().run_id;
    let content = |text: &str, append| AgentEvent::Content {
        key: "text".into(),
        kind: ContentKind::Text,
        text: text.into(),
        append,
        name: None,
        state: RunState::Running,
    };
    apply(
        &repo,
        run,
        vec![
            content("one", false),
            content(" two", true),
            AgentEvent::ToolCallUpsert {
                key: "tool".into(),
                name: Some("Bash".into()),
                title: None,
                status: ToolStatus::Completed,
                input: Some("{\"command\":\"pwd\"}".into()),
                output: Some("here".into()),
                error: None,
            },
            AgentEvent::PlanText {
                key: "plan".into(),
                text: "step".into(),
                append: false,
                final_: true,
            },
            AgentEvent::QuestionRequest {
                request_id: "q".into(),
                question: "Where?".into(),
            },
            AgentEvent::RequestResolved {
                request_id: "q".into(),
            },
            AgentEvent::PermissionRequest {
                request_id: "p".into(),
                title: "Write?".into(),
                details: None,
            },
        ],
    );
    let view = repo.session_view(session).unwrap().runs.remove(0).view;
    assert_eq!(view.messages.len(), 2);
    assert_eq!(
        view.messages[1].value.blocks,
        [ContentBlock::text("one two")]
    );
    assert_eq!(view.tools.len(), 1);
    assert_eq!(view.tools[0].value.output, [ContentBlock::text("here")]);
    assert_eq!(view.plans.len(), 1);
    assert_eq!(view.plans[0].value.text, "step");
    assert_eq!(view.interactions.len(), 2);
    assert_eq!(view.interactions[0].value.state, InteractionState::Resolved);
    assert_eq!(view.interactions[1].value.state, InteractionState::Pending);
}

#[test]
fn snapshot_only_content_keeps_attachment_order_and_terminal_echo_does_not_repeat_text() {
    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    let frame = json!({"type":"assistant","session_id":"s","message":{"id":"m","content":[
        {"type":"image","source":{"type":"url","url":"https://example.com/a.png"}},
        {"type":"text","text":"hello"}
    ]}});
    views(parser.parse(&frame), &mut view);
    assert_eq!(view.messages.len(), 2);
    assert!(matches!(
        view.messages[0].value.blocks.first(),
        Some(ContentBlock::Image(_))
    ));
    assert_eq!(view.messages[1].value.blocks, [ContentBlock::text("hello")]);
    let result = json!({"type":"result","session_id":"s","subtype":"success","result":"hello"});
    views(parser.parse(&result), &mut view);
    assert_eq!(view.messages.len(), 2);
    let mut only_result = ViewState::default();
    views(ClaudeParser::default().parse(&result), &mut only_result);
    assert_eq!(only_result.messages.len(), 1);
    assert_eq!(
        only_result.messages[0].value.blocks,
        [ContentBlock::text("hello")]
    );
}

#[test]
fn turn_snapshot_projects_missing_items_and_journals_only_the_frame_received() {
    let mut parser = CodexParser::default();
    let mut view = ViewState::default();
    let command = json!({"id":"cmd","type":"commandExecution","command":"pwd","status":"completed","aggregatedOutput":"here"});
    let compaction = json!({"id":"gc","type":"contextCompaction","summary":"summary"});
    views(
        parser.parse(&codex(
            "item/completed",
            json!({"threadId":"s","item":compaction}),
        )),
        &mut view,
    );
    views(
        parser.parse(&codex(
            "item/agentMessage/delta",
            json!({"threadId":"s","itemId":"answer","delta":"Hel"}),
        )),
        &mut view,
    );
    let frame = codex(
        "turn/completed",
        json!({"threadId":"s","turn":{"id":"t","status":"completed","items":[
            compaction, command, {"id":"answer","type":"agentMessage","text":"Hello"}
        ]}}),
    );
    for _ in 0..2 {
        let events = parser.parse(&frame);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::Protocol(_)))
                .count(),
            1
        );
        views(events, &mut view);
    }
    assert_eq!(view.compactions.len(), 1);
    assert_eq!(view.tools.len(), 1);
    assert_eq!(view.tools[0].value.combined_output.as_deref(), Some("here"));
    assert_eq!(view.messages.len(), 1);
    assert_eq!(view.messages[0].value.blocks, [ContentBlock::text("Hello")]);
    assert!(view.messages[0].value.final_);
}

#[test]
fn terminal_answer_survives_earlier_commentary_and_multiblock_echo_is_deduplicated() {
    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    let reply = |id, parts: Vec<&str>| {
        json!({"type":"assistant","session_id":"s","message":{
            "id":id,"content":parts.iter().map(|s|json!({"type":"text","text":s})).collect::<Vec<_>>()
        }})
    };
    let result = |text| json!({"type":"result","subtype":"success","session_id":"s","result":text});
    views(
        parser.parse(&reply("comment", vec!["Looking into it."])),
        &mut view,
    );
    views(parser.parse(&result("Here is the answer.")), &mut view);
    assert_eq!(
        view.messages[1].value.phase,
        Some(MessagePhase::FinalAnswer)
    );
    assert_eq!(
        view.messages[1].value.blocks,
        [ContentBlock::text("Here is the answer.")]
    );

    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    views(
        parser.parse(&reply("answer", vec!["First", "Second"])),
        &mut view,
    );
    views(parser.parse(&result("First\n\nSecond")), &mut view);
    assert_eq!(view.messages.len(), 2);

    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    for e in [
        json!({"type":"message_start","message":{"id":"one"}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Part"}}),
    ] {
        views(parser.parse(&stream(e, None)), &mut view);
    }
    views(parser.parse(&result("Partial answer")), &mut view);
    assert_eq!(view.messages.len(), 1);
    assert_eq!(
        view.messages[0].value.blocks,
        [ContentBlock::text("Partial answer")]
    );
}

#[test]
fn output_limit_is_reported_on_the_final_reply_only() {
    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    let limited = json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"}});
    views(parser.parse(&stream(limited.clone(), None)), &mut view);
    assert!(view.notices.is_empty());
    let result = json!({"type":"result","session_id":"s","subtype":"success","result":"Hi"});
    views(parser.parse(&result), &mut view);
    assert_eq!(view.notices.len(), 1);
    assert!(view.notices[0].value.text.contains("输出长度上限"));

    let mut parser = ClaudeParser::default();
    let mut view = ViewState::default();
    views(parser.parse(&stream(limited, None)), &mut view);
    views(
        parser.parse(&stream(
            json!({"type":"message_start","message":{"id":"continuation"}}),
            None,
        )),
        &mut view,
    );
    views(parser.parse(&result), &mut view);
    assert!(view.notices.is_empty());
}

#[test]
fn display_receipts_keep_question_labels_redact_private_input_and_handle_empty_forms() {
    use fastvibe_core::harness::model::*;
    use std::collections::BTreeMap;
    let question = Question {
        id: "target".into(),
        title: None,
        text: "Choose a target".into(),
        options: vec![Choice {
            id: "staging".into(),
            label: "Staging server".into(),
            description: None,
        }],
        multiple: true,
        allow_text: true,
        skippable: false,
        secret: false,
    };
    let secret = Question {
        id: "token".into(),
        secret: true,
        ..question.clone()
    };
    let ask = Interaction {
        id: "ask".into(),
        title: "Answer".into(),
        state: InteractionState::Pending,
        followup: None,
        reply: None,
        body: InteractionBody::Questions(vec![question, secret]),
    };
    let answers = InteractionResponse::Answers(BTreeMap::from([
        ("target".into(), vec!["staging".into(), "my comment".into()]),
        ("token".into(), vec!["PRIVATE_FIXTURE".into()]),
    ]));
    ask.validate_response(&answers).unwrap();
    let reply = ask.recordable_reply(&answers).unwrap();
    let json = serde_json::to_string(&reply).unwrap();
    assert!(!json.contains("PRIVATE_FIXTURE"));
    assert_eq!(
        reply,
        InteractionReply::Answers(BTreeMap::from([
            (
                "target".into(),
                AnswerRecord::Visible(vec!["Staging server".into(), "my comment".into()])
            ),
            ("token".into(), AnswerRecord::Private),
        ]))
    );
    let mut stored = serde_json::to_value(&ask).unwrap();
    for q in stored["body"]["Questions"].as_array_mut().unwrap() {
        q.as_object_mut().unwrap().remove("skippable");
    }
    let legacy: Interaction = serde_json::from_value(stored).unwrap();
    assert_eq!(legacy, ask);
    let missing = InteractionResponse::Answers(BTreeMap::new());
    assert!(legacy.validate_response(&missing).is_err());
    assert_eq!(legacy.recordable_reply(&missing), None);
    let form = Interaction {
        body: InteractionBody::Form {
            server: None,
            message: None,
            page: None,
            fields: vec![],
            url: None,
            supported: true,
        },
        ..ask
    };
    assert_eq!(
        form.recordable_reply(&InteractionResponse::Form(BTreeMap::new())),
        Some(InteractionReply::Submitted)
    );
}

#[test]
fn async_question_titles_and_choices_survive_item_updates_and_history_replay() {
    let (repo, session) = fixture();
    let run = repo.prepare(session, "Check the build").unwrap().run_id;
    let mut replay = repo.session_view(session).unwrap();
    let mut parser = CodexParser::default();
    let item = json!({"type":"agentMessage","id":"ask","phase":"final_answer","delivery":"async",
    "text":"Which checks?", "questions":[
        {"title":"Which checks?", "options":["Lint","Tests"]}, {"title":"Anything else?"}
    ]});
    let expected = "1. Which checks?\n   - Lint\n   - Tests\n2. Anything else?";
    for method in ["item/started", "item/completed"] {
        apply(
            &repo,
            run,
            parser.parse(&codex(method, json!({"threadId":"root","item":item}))),
        );
        let page = repo.session_changes(replay.cursor, 100).unwrap();
        for change in &page.changes {
            replay.apply(change).unwrap();
        }
        let current = repo.session_view(session).unwrap();
        assert_eq!(replay, current);
        let view = &current.runs[0].view;
        let asks: Vec<_> = view
            .messages
            .iter()
            .filter(|m| m.value.id == "ask")
            .collect();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].value.role, Role::Assistant);
        assert_eq!(asks[0].value.blocks, [ContentBlock::text(expected)]);
        assert_ne!(view.state, Some(RunState::Waiting));
    }

    let mut introduction = item.clone();
    introduction["text"] = json!(format!("Before I start:\n\n{expected}"));
    let mut with_intro = ViewState::default();
    views(
        CodexParser::default().parse(&codex(
            "item/completed",
            json!({"threadId":"root","item":introduction}),
        )),
        &mut with_intro,
    );
    assert_eq!(
        with_intro.interactions[0]
            .value
            .followup
            .as_ref()
            .unwrap()
            .introduction
            .as_deref(),
        Some("Before I start:")
    );
    let mut snapshot_only = item;
    snapshot_only.as_object_mut().unwrap().remove("text");
    let mut recovered = ViewState::default();
    views(CodexParser::default().parse(&codex("turn/completed",
        json!({"threadId":"root","turn":{"id":"t","status":"completed","items":[snapshot_only]}}))), &mut recovered);
    assert_eq!(
        recovered.messages[0].value.blocks,
        [ContentBlock::text(expected)]
    );
}

#[test]
fn streamed_codex_text_survives_empty_completion_and_a_richer_turn_snapshot() {
    let (repo, session) = fixture();
    let run = repo.prepare(session, "hello").unwrap().run_id;
    let mut replay = repo.session_view(session).unwrap();
    let mut parser = CodexParser::default();
    let send = |parser: &mut CodexParser, name, params| {
        apply(&repo, run, parser.parse(&codex(name, params)));
    };
    let reply = || {
        let view = repo.session_view(session).unwrap();
        assert_eq!(view.runs[0].view.messages.len(), 2);
        let message = view.runs[0].view.messages[1].value.clone();
        let text = repo.messages(session).unwrap().pop().unwrap().content;
        assert_eq!(message.blocks.first(), Some(&ContentBlock::text(&text)));
        (text, message.phase)
    };
    send(
        &mut parser,
        "item/agentMessage/delta",
        json!({"threadId":"s","itemId":"a","delta":"Hi!"}),
    );
    let close = json!({"threadId":"s","item":{"id":"a","type":"agentMessage","text":""}});
    send(&mut parser, "item/completed", close.clone());
    send(&mut parser, "item/completed", close);
    assert_eq!(reply(), ("Hi!".into(), None));
    let full = json!({"threadId":"s","turn":{"id":"t","status":"completed","items":[{"id":"a","type":"agentMessage","phase":"final_answer","text":"Hi! How can I help?"}]}});
    send(&mut parser, "turn/completed", full.clone());
    send(&mut parser, "turn/completed", full);
    assert_eq!(
        reply(),
        (
            "Hi! How can I help?".into(),
            Some(MessagePhase::FinalAnswer)
        )
    );
    let page = repo.session_changes(replay.cursor, 100).unwrap();
    for event in page.changes {
        replay.apply(&event).unwrap();
    }
    assert_eq!(replay, repo.session_view(session).unwrap());
}

#[test]
fn stored_data_uri_and_inline_tool_results_have_one_visible_copy() {
    let data = "DATA:application/pdf;BASE64,YQ==";
    let block = ContentBlock::File(Resource {
        source: ResourceSource::Url(data.into()),
        name: None,
        media_type: None,
        inline_text: None,
    });
    let mut tool = ToolView::new("tool".into());
    tool.kind = ToolKind::Mcp;
    tool.output = serde_json::from_value(serde_json::to_value([block]).unwrap()).unwrap();
    assert!(
        matches!(tool.output.as_slice(), [ContentBlock::File(Resource { source: ResourceSource::Inline {media_type, data}, .. })] if media_type == "application/pdf" && data.as_ref() == "YQ==")
    );
    let snapshot = json!({"content":[{"type":"resource","resource":{"uri":data}}]});
    assert!(tool.output_represents(&snapshot.to_string()));
    assert!(!tool.output_represents("another diagnostic"));
}

#[test]
fn native_tool_frames_publish_one_typed_result_including_empty_failures() {
    let raw = json!([{"type":"text","text":"output"},
        {"type":"image","data":"eA==","mimeType":"image/png"},
        {"type":"resource_link","name":"notes","uri":"file:///repo/%E7%AC%94%E8%AE%B0.pdf"},
        {"type":"resource","resource":{"uri":"data:application/pdf;base64,YQ==","mimeType":"application/pdf"}},
    ]);
    for (content, fail) in [(raw, false), (json!([]), true)] {
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        claude.parse(
            &json!({"type":"assistant","session_id":"root","message":{"id":"a","content":[
            {"type":"tool_use","id":"tool","name":"mcp__docs__lookup","input":{}}]}}),
        );
        let frames = [
            codex.parse(&json!({"method":"item/completed","params":{"threadId":"root","item":{
                "type":"mcpToolCall","id":"tool","server":"docs","tool":"lookup","status":"completed",
                "result":{"content":content,"isError":fail}}}})),
            claude.parse(&json!({"type":"user","session_id":"root","message":{"content":[
                {"type":"tool_result","tool_use_id":"tool","content":content,"is_error":fail}]}})),
        ];
        for frame in frames {
            let mut tools = frame.iter().filter_map(|e| match e {
                AgentEvent::Normalized(e) => match &e.change {
                    Change::Tool(t) => Some(t),
                    _ => None,
                },
                _ => None,
            });
            let result = tools.next().expect("native tool step");
            assert!(
                tools.next().is_none(),
                "serialized result escaped into the transcript"
            );
            assert!(result.combined_output.is_none());
            if fail {
                assert_eq!(result.display_status(), ToolStatus::Failed);
                assert!(result.output.is_empty());
                assert!(result.error.is_none());
            } else {
                assert_eq!(result.display_status(), ToolStatus::Completed);
                let [
                    ContentBlock::Text { text, .. },
                    ContentBlock::Image(_),
                    ContentBlock::File(link),
                    ContentBlock::File(bytes),
                ] = result.output.as_slice()
                else {
                    panic!("expected the original text, picture, file link and inline document")
                };
                assert_eq!(text, "output");
                assert_eq!(link.name.as_deref(), Some("notes"));
                assert!(
                    matches!(&link.source, ResourceSource::Url(s) if s == "file:///repo/%E7%AC%94%E8%AE%B0.pdf")
                );
                assert!(
                    matches!(&bytes.source, ResourceSource::Inline {media_type,data} if media_type == "application/pdf" && data.as_ref() == "YQ==")
                );
            }
        }
    }
}

#[test]
fn mcp_form_fields_keep_wire_order_names_and_types_across_both_drivers() {
    // Parse the wire text to exercise property order independently of json! construction.
    let schema:Value = serde_json::from_str(r#"{"type":"object","required":["zone","days","on","date"],"properties":{
      "zone":{"type":"string","oneOf":[{"const":"ap","title":"Asia Pacific"},{"const":"eu","title":"Europe"}],"default":"ap"},
      "days":{"type":"array","items":{"anyOf":[{"const":"mon","title":"Monday"},{"const":"sun","title":"Sunday"}]},"minItems":1,"maxItems":2},
      "on":{"type":"boolean"},"date":{"type":"string","format":"date"},
      "build":{"type":"integer","enum":[1,2],"enumNames":["First","Second"]},
      "time":{"type":"string","format":"date-time"},"url":{"type":"string","format":"uri"},"email":{"type":"string","format":"email"}
    }}"#).unwrap();
    let request = |h| {
        HarnessRequest {
            harness: h,
            request_id: "f".into(),
            wire_id: json!("f"),
            method: "mcp".into(),
            kind: RequestKind::Elicitation,
            params: if h == HarnessId::Codex {
                json!({"serverName":"calendar","message":"Choose","requestedSchema":schema})
            } else {
                json!({"mcp_server_name":"calendar","message":"Choose","requested_schema":schema})
            },
        }
        .interaction()
    };
    let form = request(HarnessId::Codex);
    assert_eq!(request(HarnessId::ClaudeCode), form);
    let InteractionBody::Form {
        server,
        message,
        fields,
        supported,
        ..
    } = &form.body
    else {
        panic!()
    };
    assert!(*supported);
    assert_eq!(server.as_deref(), Some("calendar"));
    assert_eq!(message.as_deref(), Some("Choose"));
    assert_eq!(
        fields.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        [
            "zone", "days", "on", "date", "build", "time", "url", "email"
        ]
    );
    assert_eq!(fields[0].choices, [json!("ap"), json!("eu")]);
    assert_eq!(fields[0].choice_label(1), "Europe");
    assert_eq!(fields[1].choice_items().unwrap().choice_label(1), "Sunday");
    assert_eq!(fields[4].choice_label(0), "First");
    let valid = BTreeMap::from([
        ("zone".into(), json!("ap")),
        ("on".into(), json!(false)),
        ("days".into(), json!(["sun"])),
        ("date".into(), json!("2028-02-29")),
        ("build".into(), json!(1)),
        ("time".into(), json!("2028-02-29T18:33+08:00")),
        ("url".into(), json!("https://example.com/")),
        ("email".into(), json!("u@a.co")),
    ]);
    let response = InteractionResponse::Form(valid.clone());
    form.validate_response(&response).unwrap();
    let Some(InteractionReply::Answers(answers)) = form.recordable_reply(&response) else {
        panic!("accepted form needs its display receipt")
    };
    for (id, label) in [
        ("zone", "Asia Pacific"),
        ("days", "Sunday"),
        ("on", "否"),
        ("date", "2028-02-29"),
        ("build", "First"),
        ("time", "2028-02-29T18:33+08:00"),
        ("url", "https://example.com/"),
        ("email", "u@a.co"),
    ] {
        assert_eq!(answers[id], AnswerRecord::Visible(vec![label.into()]));
    }
    for (key, value) in [
        ("zone", json!("Europe")),
        ("days", json!([])),
        ("days", json!(["sun", "sun"])),
        ("days", json!(["invalid"])),
        ("on", json!("false")),
        ("date", json!("2026-02-29")),
        ("build", json!("First")),
        ("time", json!("2028-02-29T18:33")),
        ("time", json!("2028-02-29 18:33:00Z")),
        ("time", json!("2028-02-29T18:33:60Z")),
        ("email", json!("u@@a.co")),
        ("url", json!("file:///tmp/notes")),
    ] {
        let mut data = valid.clone();
        data.insert(key.into(), value);
        assert!(
            form.validate_response(&InteractionResponse::Form(data))
                .is_err(),
            "{key}"
        );
    }
    let mut old = serde_json::to_value(&form).unwrap();
    let body = old["body"]["Form"].as_object_mut().unwrap();
    for key in ["server", "message", "page"] {
        body.remove(key);
    }
    for f in body["fields"].as_array_mut().unwrap() {
        for key in ["choice_labels", "format", "unique_items"] {
            f.as_object_mut().unwrap().remove(key);
        }
    }
    assert!(serde_json::from_value::<Interaction>(old).is_ok());
}

#[test]
fn web_request_completion_updates_only_the_matching_row_and_survives_replay() {
    let (repo, session) = fixture();
    let run = repo.prepare(session, "settings").unwrap().run_id;
    let mut replay = repo.session_view(session).unwrap();
    let mut parser = ClaudeParser::default();
    apply(&repo, run, vec![AgentEvent::SessionReady("root".into())]);
    let done = json!({"type":"system","subtype":"elicitation_complete","mcp_server_name":"one","elicitation_id":"page","session_id":"root","uuid":"done"});
    for (name, server, decision) in [
        ("one", "one", "open"),
        ("two", "two", "open"),
        ("declined", "one", "decline"),
    ] {
        let req = HarnessRequest {
            harness: HarnessId::ClaudeCode,
            request_id: name.into(),
            wire_id: json!(name),
            method: "elicitation".into(),
            kind: RequestKind::Elicitation,
            params: json!({"mcp_server_name":server,"display_name":"My service","mode":"url","url":"https://example.com/account","elicitation_id":"page"}),
        };
        repo.apply(run, &AgentEvent::RequestOpened(req)).unwrap();
        if name == "one" {
            apply(&repo, run, parser.parse(&done));
        }
        apply(
            &repo,
            run,
            vec![
                update(Change::InteractionReply {
                    id: name.into(),
                    reply: InteractionReply::Choice(decision.into()),
                }),
                AgentEvent::RequestResolved {
                    request_id: name.into(),
                },
            ],
        );
    }
    let mut child = done.clone();
    child["parent_tool_use_id"] = json!("elsewhere");
    apply(&repo, run, parser.parse(&child));
    let complete = |view: &SessionView| {
        view.runs[0]
            .view
            .interactions
            .iter()
            .map(|i| {
                let InteractionBody::Form { page: Some(p), .. } = &i.value.body else {
                    panic!()
                };
                assert_eq!(i.value.state, InteractionState::Resolved);
                p.completed
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        complete(&repo.session_view(session).unwrap()),
        [false, false, false]
    );
    apply(&repo, run, parser.parse(&done));
    apply(&repo, run, parser.parse(&done));
    let current = repo.session_view(session).unwrap();
    assert_eq!(complete(&current), [true, false, false]);
    for c in repo.session_changes(replay.cursor, 100).unwrap().changes {
        replay.apply(&c).unwrap();
    }
    assert_eq!(replay, current);
}
