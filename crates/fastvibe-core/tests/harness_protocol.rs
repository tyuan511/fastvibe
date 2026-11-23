use fastvibe_core::harness::{protocol::*, *};
use serde_json::{Value, json};

fn native(events: &[AgentEvent]) -> &ProtocolEvent {
    match &events[0] {
        AgentEvent::Protocol(p) => p,
        _ => panic!("missing wire event"),
    }
}
fn codex(method: &str, params: Value) -> Value {
    json!({"method":method,"params":params})
}
fn stream(event: Value) -> Value {
    json!({"type":"stream_event","session_id":"s","event":event})
}
fn texts(events: &[AgentEvent]) -> Vec<(&str, &str, bool, bool)> {
    events
        .iter()
        .filter_map(|e| {
            if let AgentEvent::MessageUpsert {
                key,
                text,
                append,
                final_,
                ..
            } = e
            {
                Some((key.as_str(), text.as_str(), *append, *final_))
            } else {
                None
            }
        })
        .collect()
}
fn tool(events: &[AgentEvent]) -> (&str, ToolStatus, Option<&str>, Option<&str>) {
    events
        .iter()
        .find_map(|e| {
            if let AgentEvent::ToolCallUpsert {
                key,
                status,
                input,
                output,
                ..
            } = e
            {
                Some((key.as_str(), *status, input.as_deref(), output.as_deref()))
            } else {
                None
            }
        })
        .unwrap()
}
#[test]
fn pinned_codex_inventory_is_typed_and_lossless() {
    let inventory: Value =
        serde_json::from_str(include_str!("fixtures/event-inventory.json")).unwrap();
    for (group, request) in [("codex_notifications", false), ("codex_requests", true)] {
        for name in inventory[group].as_array().unwrap() {
            let mut frame = codex(
                name.as_str().unwrap(),
                json!({"threadId":"s","turnId":"t","future":{"a":[1,2]}}),
            );
            if request {
                frame["id"] = json!(7);
            }
            let events = parse_codex(&frame);
            let p = native(&events);
            assert_eq!(p.payload, frame);
            assert_eq!(p.scope.session_id.as_deref(), Some("s"));
            assert!(
                !matches!(
                    p.kind,
                    WireEventKind::CodexNotification(CodexNotification::Unknown)
                        | WireEventKind::CodexRequest(CodexRequest::Unknown)
                ),
                "{name}"
            );
            let encoded = serde_json::to_string(&events).unwrap();
            assert_eq!(
                serde_json::from_str::<Vec<AgentEvent>>(&encoded).unwrap(),
                events
            );
        }
    }
    for kind in inventory["codex_items"].as_array().unwrap() {
        let events = parse_codex(&codex(
            "item/completed",
            json!({"item":{"id":"i","type":kind,"future":42}}),
        ));
        assert!(
            !matches!(
                native(&events).item_kind,
                Some(CodexItemKind::Unknown) | None
            ),
            "{kind}"
        );
    }
}
#[test]
fn pinned_claude_inventory_is_typed_and_lossless() {
    let inventory: Value =
        serde_json::from_str(include_str!("fixtures/event-inventory.json")).unwrap();
    for name in inventory["claude_messages"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        let (typ, sub) = name.split_once('/').unwrap_or((name, ""));
        let frame = json!({"type":typ,"subtype":sub,"session_id":"s","uuid":"u","future":[1,2]});
        let events = ClaudeParser::default().parse(&frame);
        let p = native(&events);
        assert!(
            !matches!(p.kind, WireEventKind::Claude(ClaudeMessageKind::Unknown)),
            "{name}"
        );
        assert_eq!(p.payload, frame);
        assert_eq!(
            serde_json::from_value::<Vec<AgentEvent>>(serde_json::to_value(&events).unwrap())
                .unwrap(),
            events
        );
    }
}
#[test]
fn unknown_and_malformed_frames_are_retained_without_fake_transcript_entries() {
    for frame in [
        json!(null),
        json!([1]),
        json!({"method":"new/thing","params":{"payload":1}}),
    ] {
        let events = parse_codex(&frame);
        assert_eq!(native(&events).payload, frame);
        assert_eq!(
            events
                .iter()
                .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
                .count(),
            1
        );
    }
    let frame = json!({"type":"system","subtype":"future","new":{"k":1}});
    let events = ClaudeParser::default().parse(&frame);
    assert_eq!(native(&events).payload, frame);
    assert_eq!(
        events
            .iter()
            .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
            .count(),
        1
    );
}
#[test]
fn codex_text_and_reasoning_segments_keep_stable_distinct_keys() {
    let mut p = CodexParser::default();
    let delta = p.parse(&codex(
        "item/agentMessage/delta",
        json!({"itemId":"a","delta":"hi"}),
    ));
    assert_eq!(texts(&delta), vec![("a", "hi", true, false)]);
    let done = p.parse(&codex(
        "item/completed",
        json!({"item":{"id":"a","type":"agentMessage","text":"hi"}}),
    ));
    assert_eq!(texts(&done), vec![("a", "hi", false, true)]);
    for (method, index, key) in [
        (
            "item/reasoning/summaryTextDelta",
            "summaryIndex",
            "r-summary-1",
        ),
        ("item/reasoning/textDelta", "contentIndex", "r-reasoning-1"),
    ] {
        let e = p.parse(&codex(method, json!({"itemId":"r","delta":"x",index:1})));
        assert_eq!(texts(&e), vec![(key, "x", true, false)]);
    }
    let done = p.parse(&codex(
        "item/completed",
        json!({"item":{"id":"r","type":"reasoning","summary":["a","x"],"content":["b","x"]}}),
    ));
    assert_eq!(
        texts(&done),
        vec![
            ("r-summary-0", "a", false, true),
            ("r-summary-1", "x", false, true),
            ("r-reasoning-0", "b", false, true),
            ("r-reasoning-1", "x", false, true)
        ]
    );
}
#[test]
fn codex_tool_output_accumulates_then_final_snapshot_replaces_without_duplication() {
    let mut p = CodexParser::default();
    p.parse(&codex(
        "item/started",
        json!({"item":{"type":"commandExecution","id":"c","command":"echo hello"}}),
    ));
    for (delta, want) in [("hel", "hel"), ("lo", "hello")] {
        let e = p.parse(&codex(
            "item/commandExecution/outputDelta",
            json!({"itemId":"c","delta":delta}),
        ));
        assert_eq!(
            tool(&e),
            ("c", ToolStatus::Running, Some("echo hello"), Some(want))
        );
    }
    let e=p.parse(&codex("item/completed",json!({"item":{"type":"commandExecution","id":"c","status":"completed","command":"echo hello","aggregatedOutput":"hello"}})));
    assert_eq!(
        tool(&e),
        (
            "c",
            ToolStatus::Completed,
            Some("echo hello"),
            Some("hello")
        )
    );
}
#[test]
fn codex_tool_results_and_failures_are_exposed() {
    let e = parse_codex(&codex(
        "item/completed",
        json!({"item":{"type":"mcpToolCall","id":"m","tool":"read","arguments":{"path":"a"},"result":{"content":[{"type":"text","text":"ok"}]},"status":"completed"}}),
    ));
    assert_eq!(tool(&e).1, ToolStatus::Completed);
    assert!(tool(&e).3.unwrap().contains("ok"));
    let e = parse_codex(&codex(
        "item/completed",
        json!({"item":{"type":"dynamicToolCall","id":"d","tool":"f","success":false,"status":"completed","contentItems":[{"type":"inputText","text":"failed"}]}}),
    ));
    assert_eq!(tool(&e).1, ToolStatus::Failed);
}
#[test]
fn codex_plan_usage_compaction_and_terminal_statuses_are_normalized() {
    let p = parse_codex(&codex(
        "turn/plan/updated",
        json!({"turnId":"t","explanation":"why","plan":[{"step":"test","status":"inProgress"}]}),
    ));
    assert!(matches!(&p[1],AgentEvent::PlanUpsert{entries,..} if entries[0].content=="test"));
    let u = parse_codex(&codex(
        "thread/tokenUsage/updated",
        json!({"tokenUsage":{"total":{"inputTokens":10,"outputTokens":5,"reasoningOutputTokens":2,"cachedInputTokens":3},"last":{},"modelContextWindow":200000}}),
    ));
    assert!(matches!(
        u[1],
        AgentEvent::Usage {
            input_tokens: Some(10),
            output_tokens: Some(5),
            reasoning_tokens: Some(2),
            ..
        }
    ));
    assert!(matches!(
        parse_codex(&codex("thread/compacted", json!({})))[1],
        AgentEvent::Compaction { .. }
    ));
    for (status, want) in [
        ("completed", RunState::Completed),
        ("failed", RunState::Failed),
        ("interrupted", RunState::Stopped),
    ] {
        let e = parse_codex(&codex(
            "turn/completed",
            json!({"turn":{"status":status,"error":{"message":"error"}}}),
        ));
        assert!(matches!(e[1],AgentEvent::TurnCompleted{state,..} if state==want));
        assert!(!e.iter().any(|e| matches!(e, AgentEvent::Finished { .. })));
    }
}
#[test]
fn claude_stream_final_snapshot_and_block_stop_have_same_key() {
    let mut p = ClaudeParser::default();
    p.parse(&stream(
        json!({"type":"message_start","message":{"id":"m"}}),
    ));
    p.parse(&stream(
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"a"}}),
    ));
    let delta = p.parse(&stream(
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"b"}}),
    ));
    assert_eq!(native(&delta).scope.message_id.as_deref(), Some("m"));
    assert_eq!(texts(&delta), vec![("m-0", "b", true, false)]);
    let stop = p.parse(&stream(json!({"type":"content_block_stop","index":0})));
    assert_eq!(texts(&stop), vec![("m-0", "ab", false, true)]);
    let final_ = p.parse(
        &json!({"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"ab"}]}}),
    );
    assert_eq!(texts(&final_), vec![("m-0", "ab", false, true)]);
}
#[test]
fn claude_partial_tool_json_accumulates_and_result_preserves_input() {
    let mut p = ClaudeParser::default();
    p.parse(&stream(
        json!({"type":"message_start","message":{"id":"m"}}),
    ));
    p.parse(&stream(json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"tool","name":"Bash","input":{}}})));
    for partial in ["{\"command\":", "\"pwd\"}"] {
        p.parse(&stream(json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":partial}})));
    }
    let stop = p.parse(&stream(json!({"type":"content_block_stop","index":1})));
    assert_eq!(
        tool(&stop),
        (
            "tool",
            ToolStatus::Running,
            Some("{\"command\":\"pwd\"}"),
            None
        )
    );
    let result=p.parse(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool","content":"/tmp","is_error":false}]}}));
    assert_eq!(
        tool(&result),
        (
            "tool",
            ToolStatus::Completed,
            Some("{\"command\":\"pwd\"}"),
            Some("/tmp")
        )
    );
}
#[test]
fn claude_thinking_signature_citations_and_multimodal_content_survive() {
    let mut p = ClaudeParser::default();
    p.parse(&stream(
        json!({"type":"message_start","message":{"id":"m"}}),
    ));
    let start=p.parse(&stream(json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"think"}})));
    assert_eq!(texts(&start), vec![("m-0", "think", false, false)]);
    for delta in [
        json!({"type":"signature_delta","signature":"secret"}),
        json!({"type":"citations_delta","citation":{"url":"https://example.org"}}),
    ] {
        let frame = stream(json!({"type":"content_block_delta","index":0,"delta":delta}));
        let events = p.parse(&frame);
        assert_eq!(
            events
                .iter()
                .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
                .count(),
            1
        );
        assert_eq!(native(&events).payload, frame);
    }
    let frame = json!({"type":"assistant","message":{"id":"m","content":[{"type":"redacted_thinking","data":"opaque"},{"type":"image","source":{"type":"base64","data":"data"}}]}});
    let events = p.parse(&frame);
    assert_eq!(
        events
            .iter()
            .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
            .count(),
        1
    );
    assert_eq!(native(&events).payload, frame);
}
#[test]
fn interleaved_subagent_streams_do_not_replace_root_state_or_text() {
    let mut p = ClaudeParser::default();
    p.parse(&stream(
        json!({"type":"message_start","message":{"id":"root"}}),
    ));
    p.parse(&stream(
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
    ));
    for event in [
        json!({"type":"message_start","message":{"id":"child"}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"child"}}),
    ] {
        let events = p
            .parse(&json!({"type":"stream_event","parent_tool_use_id":"agent-tool","event":event}));
        assert_eq!(
            events
                .iter()
                .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
                .count(),
            1
        );
    }
    let e = p.parse(&stream(
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"root"}}),
    ));
    assert_eq!(texts(&e), vec![("root-0", "root", true, false)]);
    let e =
        p.parse(&json!({"type":"result","parent_tool_use_id":"agent-tool","subtype":"success"}));
    assert_eq!(
        e.iter()
            .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
            .count(),
        1
    );
}
#[test]
fn claude_replay_todos_results_and_errors_are_normalized() {
    let mut p = ClaudeParser::default();
    let e=p.parse(&json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"todo","name":"TodoWrite","input":{"todos":[{"content":"test","status":"completed"}]}}]}}));
    assert!(
        e.iter()
            .any(|e| matches!(e,AgentEvent::PlanUpsert{entries,..} if entries[0].content=="test"))
    );
    let user = p.parse(&json!({"type":"user","isReplay":true,"message":{"content":"hello"}}));
    assert_eq!(user.len(), 1);
    for subtype in [
        "error_during_execution",
        "error_max_turns",
        "error_max_budget_usd",
        "error_max_structured_output_retries",
    ] {
        let e=p.parse(&json!({"type":"result","subtype":subtype,"is_error":true,"errors":["one","two"],"usage":{"input_tokens":8,"output_tokens":2,"cache_read_input_tokens":4},"total_cost_usd":0.1}));
        assert!(e.iter().any(|e|matches!(e,AgentEvent::TurnCompleted{state:RunState::Failed,error:Some(s)} if s=="one\ntwo")));
        assert!(e.iter().any(
            |e| matches!(e,AgentEvent::Usage{input_tokens:Some(8),cost:Some(c),..} if *c==0.1)
        ));
    }
    let e = p.parse(&json!({"type":"result","subtype":"success","is_error":false}));
    assert!(matches!(
        e.iter()
            .find(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
        Some(AgentEvent::TurnCompleted {
            state: RunState::Completed,
            ..
        })
    ));
}
#[test]
fn capabilities_and_claude_command_advertise_the_implemented_transport() {
    for h in default_harnesses() {
        let c = h.capabilities();
        assert!(c.plans && c.usage && c.permissions && c.questions);
    }
    let req = AgentRequest {
        history_prefix_len: 0,
        history_attachments_len: 0,
        prompt: "--not-an-option".into(),
        attachments: Vec::new(),
        working_directory: "/tmp".into(),
        session_id: Some("s".into()),
        model: Some("opus".into()),
        reasoning: Some("high".into()),
        config: Default::default(),
    };
    let cmd = claude_command("claude", &req);
    let args = cmd
        .as_std()
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect::<Vec<_>>();
    assert!(
        args.windows(2)
            .any(|a| a == ["--input-format", "stream-json"])
    );
    assert!(
        args.windows(2)
            .any(|a| a == ["--permission-prompt-tool", "stdio"])
    );
    assert!(!args.contains(&"--not-an-option"));
}

#[test]
fn retry_and_warning_notices_expose_readable_reasons_across_adapters() {
    let codex=CodexParser::default().parse(&json!({"method":"error","params":{"willRetry":true,"error":{"message":"timeout","threadId":"opaque"}}}));
    let claude = ClaudeParser::default()
        .parse(&json!({"type":"system","subtype":"api_retry","error":{"message":"timeout"}}));
    for events in [codex, claude] {
        assert!(events.iter().any(|e|matches!(e,AgentEvent::Notice{level:NoticeLevel::Warning,text,retry:Some(_)} if text=="timeout")));
    }
    let warning = CodexParser::default()
        .parse(&json!({"method":"warning","params":{"threadId":"opaque","internalId":"routing"}}));
    assert!(warning.iter().any(|e|matches!(e,AgentEvent::Notice{text,..} if text.contains("警告")&&!text.contains("opaque"))));
    let switch = CodexParser::default()
        .parse(&json!({"method":"model/rerouted","params":{"fromModel":"a","toModel":"b"}}));
    assert!(
        switch
            .iter()
            .any(|e| matches!(e,AgentEvent::Notice{text,..} if text=="模型已切换至 b"))
    );
}

#[test]
fn adapter_notices_keep_distinct_titles_and_details_in_the_same_display_event() -> anyhow::Result<()>
{
    use fastvibe_core::{
        ReasoningLevel,
        repository::{MessageRepository, Repository},
    };
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("notices.db");
    let detail = "See https://example.org/settings";
    let frames = [
        CodexParser::default().parse(&json!({"method":"configWarning","params":{
            "summary":"Check settings","message":"Check settings","details":detail,"threadId":"routing"
        }})),
        ClaudeParser::default().parse(&json!({"type":"system","subtype":"notification",
            "title":"Check settings","message":detail,"content":detail,"level":"warning"
        })),
    ];
    for (harness, events) in [HarnessId::Codex, HarnessId::ClaudeCode]
        .into_iter()
        .zip(frames)
    {
        let repo = Repository::open(&db)?;
        let project = repo.add_project(temp.path().into())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "Check")?.run_id;
        for event in &events {
            repo.apply(run, event)?;
        }
        let live = repo.session_view(session)?;
        let notices = &live.runs[0].view.notices;
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].value.level, NoticeLevel::Warning);
        assert_eq!(
            notices[0].value.text,
            "Check settings\nSee https://example.org/settings"
        );
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let settled = repo.session_view(session)?;
        assert_eq!(settled.runs[0].view.notices, *notices);
        drop(repo);
        assert_eq!(Repository::open(&db)?.session_view(session)?, settled);
    }
    let frames = CodexParser::default().parse(&json!({"method":"error","params":{
        "error":{"message":"Request failed","additionalDetails":"Try again later","codexErrorInfo":"internal"}
    }}));
    assert!(frames.iter().any(|e| matches!(e,AgentEvent::Notice{level:NoticeLevel::Error,text,..} if text=="Request failed\nTry again later")));
    let nested = ClaudeParser::default().parse(
        &json!({"type":"system","subtype":"notification","parent_tool_use_id":"task",
            "level":"error","title":"Request failed","message":"Try again later"
        }),
    );
    assert!(nested.iter().any(|e| matches!(e,AgentEvent::Normalized(e)
        if e.scope.parent_tool_use_id.as_deref() == Some("task") && matches!(&e.change,
            model::Change::Notice{level:NoticeLevel::Error,text,..} if text=="Request failed\nTry again later"))));
    assert!(
        !nested
            .iter()
            .any(|e| matches!(e, AgentEvent::Notice { .. }))
    );
    Ok(())
}
