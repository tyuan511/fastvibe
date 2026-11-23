#![cfg(unix)]
use fastvibe_core::attachment::ImportedAttachment;
use fastvibe_core::harness::*;
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self::from_script(include_str!("fixtures/fake_harness.py"))
    }
    fn from_script(source: &str) -> Self {
        let path = std::env::temp_dir().join(format!("fastvibe-wire-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        let script = path.join("fake-cli");
        std::fs::write(&script, source).unwrap();
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
    fn request(&self, prompt: &str) -> AgentRequest {
        AgentRequest {
            history_prefix_len: 0,
            history_attachments_len: 0,
            prompt: prompt.into(),
            attachments: Vec::new(),
            working_directory: self.0.clone(),
            session_id: None,
            model: None,
            reasoning: None,
            config: Default::default(),
        }
    }
    fn run(&self, id: HarnessId, request: AgentRequest) -> AgentRun {
        let exe = self.0.join("fake-cli").to_str().unwrap().to_owned();
        let h: Box<dyn Harness> = match id {
            HarnessId::Codex => Box::new(CodexHarness { executable: exe }),
            HarnessId::ClaudeCode => Box::new(ClaudeCodeHarness { executable: exe }),
            _ => unreachable!(),
        };
        h.run(request)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn collect(id: HarnessId, prompt: &str) -> Vec<AgentEvent> {
    let f = Fixture::new();
    drain(f.run(id, f.request(prompt)), prompt == "stop")
}

#[test]
fn claude_plan_approval_applies_and_remembers_the_selected_mode() -> anyhow::Result<()> {
    use fastvibe_core::{
        ReasoningLevel,
        harness::{approval::ApprovalMode, model::InteractionResponse},
        repository::{MessageRepository, Repository},
    };
    for (mode, wire_mode) in [
        (ApprovalMode::ClaudeAuto, "auto"),
        (ApprovalMode::AcceptEdits, "acceptEdits"),
        (ApprovalMode::Ask, "default"),
    ] {
        let fixture = Fixture::new();
        let database = fixture.0.join("state.db");
        let repo = Repository::open(&database)?;
        let session = repo.create_session(repo.add_project(fixture.0.clone())?)?;
        repo.selection(
            session,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        repo.set_approval_mode(
            session,
            HarnessId::ClaudeCode,
            ApprovalMode::AcceptEdits.key(),
        )?;
        repo.set_approval_mode(session, HarnessId::ClaudeCode, ApprovalMode::Plan.key())?;
        assert_eq!(
            repo.session(session)?.preferred_build_mode(),
            ApprovalMode::AcceptEdits
        );
        let prepared = repo.prepare(session, "Review Claude plan")?;
        let run = fixture.run(prepared.harness, prepared.request);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while let Ok(event) = run.events.recv().await {
                        repo.apply(prepared.run_id, &event)?;
                        if let AgentEvent::RequestOpened(request) = &event {
                            assert_eq!(
                                repo.session(session)?.config["approval_mode"],
                                ConfigValue::String("plan".into())
                            );
                            let options: Vec<_> = request
                                .interaction()
                                .plan_build_choices()
                                .map(|(mode, _)| mode)
                                .collect();
                            assert_eq!(
                                options,
                                [
                                    ApprovalMode::ClaudeAuto,
                                    ApprovalMode::AcceptEdits,
                                    ApprovalMode::Ask
                                ]
                            );
                            run.respond(AgentCommand::Interact {
                                request_id: request.request_id.clone(),
                                response: InteractionResponse::Choice(
                                    mode.build_choice_id().unwrap().into(),
                                ),
                            })?;
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await?
            })?;
        let wire: Value =
            serde_json::from_slice(&std::fs::read(fixture.0.join("plan-answer.json"))?)?;
        assert_eq!(wire["response"]["request_id"], "review");
        assert_eq!(
            wire["response"]["response"],
            json!({
                "behavior":"allow", "toolUseID":"submit-plan",
                "updatedInput":{"plan":"# Plan","allowedPrompts":[]},
                "updatedPermissions":[{"type":"setMode","mode":wire_mode,"destination":"session"}]
            })
        );
        drop(repo);
        let repo = Repository::open(database)?;
        assert_eq!(repo.session(session)?.state, RunState::Completed);
        assert_eq!(repo.session(session)?.preferred_build_mode(), mode);
        let followup = repo.prepare(session, "Build followup")?;
        assert_eq!(followup.request.session_id.as_deref(), Some("claude-root"));
        for event in drain(fixture.run(followup.harness, followup.request), false) {
            repo.apply(followup.run_id, &event)?;
        }
        assert_eq!(
            std::fs::read_to_string(fixture.0.join("resumed-mode.txt"))?,
            wire_mode
        );
        repo.set_approval_mode(session, HarnessId::ClaudeCode, ApprovalMode::Plan.key())?;
        assert_eq!(repo.session(session)?.preferred_build_mode(), mode);
    }
    Ok(())
}

#[test]
fn codex_plan_decisions_survive_reopen_and_resume_in_the_right_mode() -> anyhow::Result<()> {
    use fastvibe_core::{
        harness::model::{InteractionReply, InteractionResponse, InteractionState},
        repository::{MessageRepository, Repository},
    };
    for (response, expected_prompt) in [
        (
            Some(InteractionResponse::Choice("approve".into())),
            Some("Implement the plan."),
        ),
        (
            Some(InteractionResponse::RevisePlan {
                note: " Add automated checks.  ".into(),
            }),
            Some("Add automated checks."),
        ),
        (Some(InteractionResponse::Choice("deny".into())), None),
        (None, Some("Continue with another plan")),
    ] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("capture-wire"), "")?;
        let database = fixture.0.join("state.db");
        let repo = Repository::open(&database)?;
        let session = repo.create_session(repo.add_project(fixture.0.clone())?)?;
        let config = [
            ("plan_mode".into(), ConfigValue::Bool(true)),
            (
                "approval_mode".into(),
                ConfigValue::String("read-only".into()),
            ),
        ]
        .into();
        repo.configure(session, config)?;
        let first = repo.prepare(session, "Propose a plan")?;
        let origin = first.run_id;
        for event in drain(fixture.run(first.harness, first.request), false) {
            repo.apply(origin, &event)?;
        }
        repo.draft(session, "unsent draft".into())?;
        let first_wire: Value =
            serde_json::from_slice(&std::fs::read(fixture.0.join("received.json"))?)?;
        assert_eq!(
            first_wire["turn"]["params"]["collaborationMode"]["mode"],
            "plan"
        );
        drop(repo);

        let repo = Repository::open(database)?;
        let initial = repo.session_view(session)?;
        let view = &initial.runs[0].view;
        assert_eq!(view.state, Some(RunState::Completed));
        assert_eq!(view.interactions.len(), 1);
        let review = &view.interactions[0].value;
        assert!(review.is_detached_plan_review());
        assert_eq!(review.state, InteractionState::Pending);
        assert_eq!(
            review.plan_markdown(),
            Some("# Plan\n\n1. Inspect the project.")
        );
        let id = &review.id;
        let approving =
            matches!(&response, Some(InteractionResponse::Choice(id)) if id == "approve");
        let next = match &response {
            Some(response) => repo.answer_plan_review(session, origin, id, response)?,
            None => Some(repo.prepare_background(session, expected_prompt.unwrap())?),
        };
        let saved = repo.session_view(session)?;
        let mut replay = initial.clone();
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, saved);
        let saved_review = &saved.runs[0].view.interactions[0].value;
        assert_eq!(repo.session(session)?.draft, "unsent draft");
        if let Some(response) = &response {
            assert_eq!(saved_review.state, InteractionState::Resolved);
            assert_eq!(saved_review.reply, review.recordable_reply(response));
        } else {
            assert_eq!(saved_review.state, InteractionState::Cancelled);
            assert_eq!(saved_review.reply, None);
        }
        assert!(
            repo.answer_plan_review(
                session,
                origin,
                id,
                &InteractionResponse::Choice("approve".into())
            )
            .is_err()
        );
        if let Some(next) = next {
            assert_eq!(Some(next.request.prompt.as_str()), expected_prompt);
            assert_eq!(next.request.session_id.as_deref(), Some("root"));
            let has_visible_prompt = saved.runs[1]
                .view
                .messages
                .iter()
                .any(|m| matches!(m.value.role, fastvibe_core::session::Role::User));
            assert_eq!(has_visible_prompt, !approving);
            assert!(
                repo.messages(session)?
                    .iter()
                    .any(|m| m.run_id == next.run_id && m.content == next.request.prompt)
            );
            for event in drain(fixture.run(next.harness, next.request), false) {
                repo.apply(next.run_id, &event)?;
            }
            let wire: Value =
                serde_json::from_slice(&std::fs::read(fixture.0.join("received.json"))?)?;
            let params = &wire["turn"]["params"];
            assert_eq!(
                params["collaborationMode"]["mode"],
                if approving { "default" } else { "plan" }
            );
            assert_eq!(params["input"][0]["text"], expected_prompt.unwrap());
            assert_eq!(
                params["approvalPolicy"],
                first_wire["turn"]["params"]["approvalPolicy"]
            );
            assert_eq!(
                params["sandboxPolicy"],
                first_wire["turn"]["params"]["sandboxPolicy"]
            );
            assert_eq!(
                repo.session(session)?.config.get("plan_mode"),
                Some(&ConfigValue::Bool(!approving))
            );
        } else {
            assert_eq!(saved.runs.len(), 1);
            assert_eq!(
                saved_review.reply,
                Some(InteractionReply::Choice("deny".into()))
            );
            assert_eq!(
                repo.session(session)?.config.get("plan_mode"),
                Some(&ConfigValue::Bool(true))
            );
        }
    }
    Ok(())
}

#[test]
fn codex_only_opens_plan_review_after_a_successful_planning_turn() {
    let fixture = Fixture::new();
    for (prompt, planning) in [("Propose a plan", false), ("Interrupt a plan", true)] {
        let mut request = fixture.request(prompt);
        request
            .config
            .insert("plan_mode".into(), ConfigValue::Bool(planning));
        let events = drain(fixture.run(HarnessId::Codex, request), false);
        assert!(events.iter().any(|event| matches!(
            event, AgentEvent::Normalized(event) if matches!(&event.change,
                model::Change::Plan(plan) if plan.final_ && plan.id == "proposal")
        )));
        assert!(!events.iter().any(|event| matches!(
            event, AgentEvent::Normalized(event) if matches!(&event.change,
                model::Change::Interaction(review) if review.is_detached_plan_review())
        )));
    }
}

fn drain(run: AgentRun, stop: bool) -> Vec<AgentEvent> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                let mut events = vec![];
                while let Ok(e) = run.events.recv().await {
                    if let AgentEvent::RequestOpened(r) = &e {
                        if stop {
                            run.stop();
                        } else {
                            run.respond(AgentCommand::QuestionResponse {
                                request_id: r.request_id.clone(),
                                answer: "yes".into(),
                            })
                            .unwrap();
                        }
                    }
                    events.push(e);
                }
                events
            })
            .await
            .expect("fake harness stalled")
        })
}
#[test]
fn both_transports_persist_one_timed_root_request_across_reopen_and_fork() -> anyhow::Result<()> {
    use fastvibe_core::{
        ReasoningLevel,
        repository::{MessageRepository, Repository},
    };
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let fixture = Fixture::new();
        let database = fixture.0.join("state.db");
        let repo = Repository::open(&database)?;
        let project = repo.add_project(fixture.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let prepared = repo.prepare(session, "measure speed")?;
        let run = prepared.run_id;
        let mut replay = repo.session_view(session)?;
        assert!(replay.runs[0].view.output_speed.is_none());
        let events = drain(fixture.run(harness, prepared.request), false);
        let mut readings = 0;
        for event in &events {
            if matches!(event, AgentEvent::Normalized(e) if matches!(e.change, model::Change::OutputSpeed(_)))
            {
                readings += 1;
            }
            repo.apply(run, event)?;
        }
        assert_eq!(readings, 1, "{harness:?}");
        for event in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&event)?;
        }
        drop(repo);
        let repo = Repository::open(database)?;
        let saved = repo.session_view(session)?;
        assert_eq!(replay, saved);
        let speed = saved.runs[0].view.output_speed.as_ref().unwrap();
        assert_eq!(
            (
                speed.totals.requests,
                speed.totals.tokens,
                speed.totals.approximate_requests
            ),
            (1, 100, 0)
        );
        let binding = repo.session(session)?;
        let expiry = saved
            .cache_expiry(&binding)
            .expect("root cache activity survived reopen");
        let catalog = repo
            .snapshot()?
            .sessions
            .into_iter()
            .find(|s| s.id == session)
            .unwrap();
        assert_eq!(catalog.prompt_cache().unwrap().expiry(), Some(expiry));
        assert_eq!(expiry.estimated, harness == HarnessId::Codex);
        assert_eq!(expiry.ttl_ms, 5 * cache::MINUTE);
        let stamps: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Normalized(e) => match &e.change {
                    model::Change::PromptCache(c) => Some(c.requested_ms),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        // Claude enriches the stream start with the exact TTL in its final snapshot.
        assert_eq!(
            stamps.len(),
            if harness == HarnessId::ClaudeCode {
                2
            } else {
                1
            }
        );
        assert!(
            stamps
                .iter()
                .all(|stamp| *stamp == expiry.requested_ms && *stamp > 0)
        );
        let mut different_model = binding.clone();
        different_model.model = "another-model".into();
        assert!(saved.cache_expiry(&different_model).is_none());
        assert!(!serde_json::to_string(&events)?.contains("cache-test@example.invalid"));
        assert!(speed.recent[0].first_token_ms.is_some());
        assert!(speed.recent[0].elapsed_ms >= 500);
        let fork = repo.fork_session_through(session, run)?;
        assert!(repo.session(fork)?.prompt_cache().is_none());
        assert!(
            repo.session_view(fork)?
                .cache_expiry(&repo.session(fork)?)
                .is_none()
        );
        assert_eq!(
            repo.session_view(fork)?.runs[0].view.output_speed.as_ref(),
            Some(speed)
        );
    }
    Ok(())
}

#[test]
fn configured_codex_executable_supplies_one_catalog_across_pages() {
    let fixture = Fixture::new();
    let harness = CodexHarness {
        executable: fixture.0.join("fake-cli").to_str().unwrap().into(),
    };
    let models = harness.discover_models().recv_blocking().unwrap().unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["gpt-6.9-sol", "gpt-6.10-sol"]
    );
    assert!(models[0].older && !models[1].older);
    assert_eq!(models[1].description, "Current family model");
}

#[test]
fn claude_routes_service_errors_to_the_owning_turn_over_stdio() {
    let events = collect(HarnessId::ClaudeCode, "service error");
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e,AgentEvent::Protocol(w) if w.is_service_error()))
            .count(),
        2
    );
    assert!(!events.iter().any(|e|matches!(e,AgentEvent::MessageUpsert{..}|AgentEvent::Notice{..})
        || matches!(e, AgentEvent::Normalized(e) if matches!(e.change,model::Change::Message(_)|model::Change::Notice{..}))));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::TurnCompleted { .. }))
            .count(),
        1
    );
    assert!(
        matches!(events.last(), Some(AgentEvent::Finished{state:RunState::Failed,error:Some(e)})
        if e=="Not logged in · Please run /login")
    );
}

#[test]
fn codex_dispatches_requests_before_ack_and_scopes_foreign_turns() {
    let events = collect(HarnessId::Codex, "normal");
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Normalized(e)
        if e.scope.session_id.as_deref() == Some("child") && matches!(&e.change,
            model::Change::Notice{level:NoticeLevel::Warning,text,..} if text=="Check the file"))));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Notice{text,..} if text=="Check the file"))
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished {
            state: RunState::Completed,
            error: None
        })
    ));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Finished { .. }))
            .count(),
        1
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,AgentEvent::Protocol(p) if p.name=="hook/started"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,AgentEvent::MessageUpsert{key,text,..} if key=="m"&&text=="hello"))
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e,AgentEvent::SessionReady(s) if s=="child"))
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e,AgentEvent::MessageUpsert{key,..} if key=="child-message"))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::TurnCompleted { .. }))
            .count(),
        1
    );
}
#[test]
fn claude_keeps_stdin_open_and_accepts_control_responses() {
    let events = collect(HarnessId::ClaudeCode, "normal");
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished {
                state: RunState::Completed,
                error: None
            })
        ),
        "{events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,AgentEvent::Protocol(p) if p.name=="system/task_started"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,AgentEvent::Usage{cost:Some(c),..} if *c==0.01))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Finished { .. }))
            .count(),
        1
    );
}
#[test]
fn stop_interrupts_a_request_before_the_turn_start_ack() {
    let events = collect(HarnessId::Codex, "stop");
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished {
            state: RunState::Stopped,
            error: None
        })
    ));
}
#[test]
fn malformed_output_and_early_eof_fail_once_without_hanging() {
    for scenario in ["malformed", "disconnect"] {
        let events = collect(HarnessId::Codex, scenario);
        assert!(matches!(
            events.last(),
            Some(AgentEvent::Finished {
                state: RunState::Failed,
                error: Some(_)
            })
        ));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::Finished { .. }))
                .count(),
            1
        );
    }
}

const PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNg+M/wHwAEAQH/cetH5QAAAABJRU5ErkJggg==";

fn wire_attachments(provider: HarnessId, resume: bool) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let f = Fixture::new();
    std::fs::write(f.0.join("capture-wire"), []).unwrap();
    let prompt = if resume {
        ""
    } else {
        "--look at 我的 draft  #2\nplease"
    };
    let mut req = f.request(prompt);
    let pasted_text = "  first line\n第二行 with  spaces\n";
    let image = STANDARD.decode(PIXEL_PNG).unwrap();
    let file = f.0.join("draft #2 (final).bin");
    let folder = f.0.join("a folder 100%");
    let picked_image = f.0.join("local screenshot.png");
    std::fs::write(&file, [0, 255, 42]).unwrap();
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&picked_image, &image).unwrap();
    let pasted = ImportedAttachment::image("clipboard.png", "image/png", image).unwrap();
    req.attachments = vec![
        pasted.clone(),
        ImportedAttachment::from_path(&file).unwrap(),
        ImportedAttachment::from_path(&folder).unwrap(),
        ImportedAttachment::text("pasted.txt", pasted_text.to_owned()).unwrap(),
        ImportedAttachment::from_path(&picked_image).unwrap(),
        pasted,
    ];
    let native_id = if provider == HarnessId::Codex {
        "root"
    } else {
        "4e1e93e2-5db7-4224-b993-e5e0435fa5f2"
    };
    if resume {
        req.session_id = Some(native_id.into());
        req.config
            .insert("approval_mode".into(), ConfigValue::String("auto".into()));
    }
    if resume && provider == HarnessId::Codex {
        req.config
            .insert("service_tier/priority".into(), ConfigValue::Bool(true));
        req.reasoning = Some("minimal".into());
    }
    let events = drain(f.run(provider, req), false);
    if resume {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::SessionReady(id) if id == native_id))
        );
    }
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished {
                state: RunState::Completed,
                error: None
            })
        ),
        "{events:?}"
    );
    let received: Value =
        serde_json::from_slice(&std::fs::read(f.0.join("received.json")).unwrap()).unwrap();
    let turn = &received["turn"];
    let args = received["argv"].as_array().unwrap();
    let (content, expected_image) = match provider {
        HarnessId::Codex => {
            let start = &received["start"];
            assert_eq!(
                start["method"],
                if resume {
                    "thread/resume"
                } else {
                    "thread/start"
                }
            );
            assert_eq!(
                start["params"]["threadId"],
                if resume { json!("root") } else { Value::Null }
            );
            assert_eq!(
                start["params"]["approvalPolicy"],
                if resume { "never" } else { "on-request" }
            );
            assert_eq!(
                start["params"]["sandbox"],
                if resume {
                    "danger-full-access"
                } else {
                    "workspace-write"
                }
            );
            assert_eq!(turn["method"], "turn/start");
            assert_eq!(turn["params"]["threadId"], "root");
            if resume {
                assert_eq!(turn["params"]["serviceTier"], "priority");
                assert_eq!(turn["params"]["effort"], "minimal");
            } else {
                assert!(turn["params"].get("serviceTier").is_none());
            }
            (
                &turn["params"]["input"],
                json!({"type":"image","url":format!("data:image/png;base64,{PIXEL_PNG}")}),
            )
        }
        HarnessId::ClaudeCode => {
            let remote_user_messages = events
                .iter()
                .filter_map(|event| match event {
                    AgentEvent::Normalized(e) => match &e.change {
                        model::Change::Message(message)
                            if message.role == fastvibe_core::Role::User =>
                        {
                            Some(message.id.as_str())
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(remote_user_messages, vec!["external-input-0"]);
            assert_eq!(
                args.windows(2)
                    .any(|pair| pair[0] == "--resume" && pair[1] == native_id),
                resume
            );
            assert_eq!(
                args.iter()
                    .any(|arg| arg == "--dangerously-skip-permissions"),
                resume
            );
            assert_eq!(turn["session_id"], if resume { native_id } else { "" });
            assert_eq!(turn["message"]["role"], "user");
            (
                &turn["message"]["content"],
                json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":PIXEL_PNG}}),
            )
        }
        _ => unreachable!(),
    };
    let mut expected = Vec::new();
    if !prompt.is_empty() {
        expected.push(json!({"type":"text","text":prompt}));
        assert!(!args.iter().any(|arg| arg == prompt));
    }
    expected.extend([
        expected_image.clone(),
        json!({"type":"text","text":format!("File: <{}>",url::Url::from_file_path(file.canonicalize().unwrap()).unwrap())}),
        json!({"type":"text","text":format!("Directory: <{}>",url::Url::from_file_path(folder.canonicalize().unwrap()).unwrap())}),
        json!({"type":"text","text":pasted_text}),
        expected_image,
    ]);
    assert_eq!(content, &Value::Array(expected));
}

#[test]
fn codex_sends_typed_images_and_paths_on_new_and_resumed_turns() {
    wire_attachments(HarnessId::Codex, false);
    wire_attachments(HarnessId::Codex, true);
}

#[test]
fn claude_sends_typed_images_and_paths_on_new_and_resumed_turns() {
    wire_attachments(HarnessId::ClaudeCode, false);
    wire_attachments(HarnessId::ClaudeCode, true);
}

/// Drive a real child stdin/stdout pair through the same event recording path as
/// the app. A protocol marker from the peer gates the command on an active turn.
fn steer_over_stdio(provider: HarnessId, next_turn: bool) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use fastvibe_core::repository::{MessageRepository, Repository};
    use fastvibe_core::{ReasoningLevel, Role};

    const FOLLOWUP: &str = "把这张图也考虑进去";
    let f = Fixture::new();
    let repo = Repository::open(f.0.join("test.sqlite")).unwrap();
    let project = repo.add_project(f.0.clone()).unwrap();
    let session = repo.create_session(project).unwrap();
    repo.selection(session, provider, "default".into(), ReasoningLevel::Default)
        .unwrap();
    let first = repo
        .prepare_draft(
            session,
            if next_turn {
                "steer-next"
            } else {
                "steer-accepted"
            },
        )
        .unwrap();
    let image = ImportedAttachment::image(
        "followup.png",
        "image/png",
        STANDARD.decode(PIXEL_PNG).unwrap(),
    )
    .unwrap();
    repo.add_draft_attachments(session, std::slice::from_ref(&image))
        .unwrap();
    let item_id = repo.queue_draft(session, FOLLOWUP).unwrap();
    let run = f.run(provider, first.request);
    let mut outcomes = vec![];
    let mut sent = false;
    let mut completed = false;
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async{
        tokio::time::timeout(Duration::from_secs(10),async{
            while let Ok(event) = run.events.recv().await {
                if matches!(&event, AgentEvent::Protocol(p) if p.name == "hook/started" || p.name == "system/task_started") {
                    assert!(!sent);
                    let (prompt, attachments) = repo.queued_input(session, item_id).unwrap();
                    run.respond(AgentCommand::Steer {item_id,prompt,attachments}).unwrap();
                    sent = true;
                }
                if let AgentEvent::SteerResult {item_id:ack, outcome} = &event {
                    assert_eq!(*ack, item_id);
                    outcomes.push(outcome.clone());
                }
                if let AgentEvent::Finished{state,error}=&event {
                    assert_eq!((*state,error.as_deref()),(RunState::Completed,None));
                    completed=true;
                }
                repo.apply(first.run_id,&event).unwrap();
            }
        }).await.expect("stdio follow-up was never acknowledged");
    });

    assert!(sent && completed);
    assert_eq!(
        outcomes,
        [if next_turn {
            SteerOutcome::NextTurn
        } else {
            SteerOutcome::Accepted
        }]
    );
    let wire: Value =
        serde_json::from_slice(&std::fs::read(f.0.join("received-steer.json")).unwrap()).unwrap();
    let (input, encoded_image) = match provider {
        HarnessId::Codex => (
            &wire["params"]["input"],
            json!({"type":"image","url":format!("data:image/png;base64,{PIXEL_PNG}")}),
        ),
        HarnessId::ClaudeCode => {
            assert_eq!(wire["uuid"], item_id.to_string());
            (
                &wire["message"]["content"],
                json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":PIXEL_PNG}}),
            )
        }
        _ => unreachable!(),
    };
    assert_eq!(
        input,
        &json!([{"type":"text","text":FOLLOWUP}, encoded_image])
    );

    let expected_run = if next_turn {
        assert_eq!(repo.session(session).unwrap().queue[0].id, item_id);
        assert!(
            !repo
                .messages(session)
                .unwrap()
                .iter()
                .any(|m| m.content == FOLLOWUP)
        );
        let next = repo.prepare_queued(session, item_id).unwrap();
        // Capture the second request too: the queued attachment must survive
        // the rejected injection and arrive on the next turn unchanged.
        std::fs::write(f.0.join("capture-wire"), []).unwrap();
        let events = drain(f.run(provider, next.request), false);
        assert!(matches!(
            events.last(),
            Some(AgentEvent::Finished {
                state: RunState::Completed,
                ..
            })
        ));
        for event in &events {
            repo.apply(next.run_id, event).unwrap();
        }
        let wire: Value =
            serde_json::from_slice(&std::fs::read(f.0.join("received.json")).unwrap()).unwrap();
        assert_eq!(&wire["turn"]["params"]["input"], input);
        next.run_id
    } else {
        first.run_id
    };
    assert!(repo.session(session).unwrap().queue.is_empty());
    let messages = repo.messages(session).unwrap();
    let user: Vec<_> = messages.iter().filter(|m| m.role == Role::User).collect();
    assert_eq!(user.len(), 2);
    assert_eq!(
        (user[1].run_id, user[1].content.as_str()),
        (expected_run, FOLLOWUP)
    );
    assert_eq!(
        user[1].attachments.as_slice(),
        std::slice::from_ref(&image.attachment)
    );

    let view = repo.session_view(session).unwrap();
    let user_views: Vec<_> = view
        .runs
        .iter()
        .flat_map(|r| &r.view.messages)
        .filter(|m| m.value.role == Role::User)
        .collect();
    assert_eq!(user_views.len(), 2);
    assert!(matches!(user_views[1].value.blocks.as_slice(),
        [model::ContentBlock::Text{text,..}, model::ContentBlock::Image(resource)]
            if text == FOLLOWUP && resource.source == model::ResourceSource::Id(image.attachment.resource_id())
    ));
}

#[test]
fn codex_persists_one_followup_through_interleaved_steer_and_user_echoes() {
    steer_over_stdio(HarnessId::Codex, false);
}

#[test]
fn claude_persists_one_followup_through_replayed_user_acks() {
    steer_over_stdio(HarnessId::ClaudeCode, false);
}

#[test]
fn codex_sends_a_late_followup_with_its_image_on_the_next_turn() {
    steer_over_stdio(HarnessId::Codex, true);
}

#[test]
fn slash_catalogs_discover_project_skills_and_only_supported_claude_commands() {
    let f = Fixture::new();
    let executable = f.0.join("fake-cli").to_string_lossy().into_owned();
    let codex = CodexHarness {
        executable: executable.clone(),
    }
    .discover_commands(f.0.clone())
    .recv_blocking()
    .unwrap()
    .unwrap();
    assert_eq!(codex[0].name, "plan");
    assert_eq!(codex.last().unwrap().name, "$fixture");
    assert!(!codex.iter().any(|c| c.name == "$hidden"));
    let claude = ClaudeCodeHarness { executable }
        .discover_commands(f.0.clone())
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert_eq!(claude.len(), 1);
    assert_eq!((&*claude[0].name, &*claude[0].hint), ("fixture", "path"));
}

#[test]
fn slash_commands_use_the_current_prompt_and_native_turn_methods() {
    let f = Fixture::new();
    std::fs::write(f.0.join("capture-wire"), b"").unwrap();
    for (prompt, method, target) in [
        (
            "/review",
            "review/start",
            Some(json!({"type":"uncommittedChanges"})),
        ),
        (
            "/review-branch my branch",
            "review/start",
            Some(json!({"type":"baseBranch","branch":"my branch"})),
        ),
        (
            "/review-commit abc123",
            "review/start",
            Some(json!({"type":"commit","sha":"abc123","title":null})),
        ),
        ("/compact", "thread/compact/start", None),
        ("/goal 修复文件搜索", "thread/goal/set", None),
        ("/rename 新标题", "thread/name/set", None),
        ("/$fixture read this", "turn/start", None),
    ] {
        let history = "旧会话里的 /plan\n";
        let mut req = f.request(&format!("{history}{prompt}"));
        req.history_prefix_len = history.len();
        let events = drain(f.run(HarnessId::Codex, req), false);
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None
                })
            ),
            "{prompt} {:?}",
            events.last()
        );
        let sent: Value =
            serde_json::from_slice(&std::fs::read(f.0.join("received.json")).unwrap()).unwrap();
        assert_eq!(sent["turn"]["method"], method);
        if let Some(target) = target {
            assert_eq!(sent["turn"]["params"]["target"], target);
        }
        if method == "thread/name/set" {
            assert!(events.iter().any(
                |e| matches!(e,AgentEvent::SessionEdit(SessionEdit::Title(t)) if t=="新标题")
            ));
        }
        if method == "turn/start" {
            let blocks = sent["turn"]["params"]["input"].as_array().unwrap();
            assert_eq!(blocks[0]["text"], format!("{history}read this"));
            assert_eq!(
                blocks[1],
                json!({"type":"skill","name":"fixture","path":"/skills/fixture/SKILL.md"})
            );
        }
    }
}

#[test]
fn status_and_plan_return_normal_messages_without_model_turns() {
    for prompt in ["/status", "/plan", "/rename"] {
        let events = collect(HarnessId::Codex, prompt);
        let messages = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Normalized(event) => match &event.change {
                    model::Change::Message(m) => Some(m),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(messages.len(), 1, "{prompt}");
        assert!(messages[0].final_);
        assert_eq!(messages[0].role, fastvibe_core::Role::Assistant);
        assert!(matches!(
            events.last(),
            Some(AgentEvent::Finished {
                state: RunState::Completed,
                ..
            })
        ));
        if prompt == "/plan" {
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::SessionEdit(SessionEdit::PlanMode(true))))
            );
        }
    }
}

fn side_events(id: HarnessId, scenario: &str) -> Vec<AgentEvent> {
    let fixture = Fixture::from_script(include_str!("fixtures/side_question.py"));
    let executable = fixture.0.join("fake-cli").to_str().unwrap().to_owned();
    std::fs::write(fixture.0.join("scenario"), scenario).unwrap();
    let driver: Box<dyn Harness> = if id == HarnessId::Codex {
        Box::new(CodexHarness { executable })
    } else {
        Box::new(ClaudeCodeHarness { executable })
    };
    let ask = side_chat::SideQuestion {
        directory: fixture.0.clone(),
        parent: (scenario != "unbound").then(|| "parent".into()),
        model: "default".into(),
        question: "why?".into(),
        conversation: "context".into(),
        previous: vec![("earlier".into(), "earlier answer".into())],
    };
    drain(driver.side_question(ask).unwrap(), false)
}

#[test]
fn side_protocols_keep_main_output_out_and_replace_streamed_text_with_the_final_snapshot() {
    for (id, scenario) in [
        (HarnessId::Codex, "native"),
        (HarnessId::Codex, "unbound"),
        (HarnessId::ClaudeCode, "native"),
    ] {
        let events = side_events(id, scenario);
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished {
                    state: RunState::Completed,
                    ..
                })
            ),
            "{events:?}"
        );
        let answers: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::MessageUpsert {
                    text,
                    append: false,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answers.last(), Some(&"first answer\n\nsecond paragraph"));
        assert!(
            !answers
                .iter()
                .any(|s| s.contains("main") || s.contains("wrong") || s.contains("ignore"))
        );
        if id == HarnessId::Codex {
            assert!(events.iter().any(|e| matches!(
                e,
                AgentEvent::Usage {
                    input_tokens: Some(7),
                    output_tokens: Some(4),
                    ..
                }
            )));
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e,AgentEvent::Notice{text,..} if text.contains("README.md")))
            );
        }
    }
}

#[test]
fn side_protocols_reject_parent_collisions_and_synthetic_answers() {
    for (id, scenario, reason) in [
        (HarnessId::Codex, "collision", "独立会话"),
        (HarnessId::ClaudeCode, "synthetic", "没有返回回答"),
    ] {
        let events = side_events(id, scenario);
        assert!(
            matches!(events.last(),Some(AgentEvent::Finished{state:RunState::Failed,error:Some(e)}) if e.contains(reason)),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::MessageUpsert { .. }))
        );
    }
}

#[test]
fn context_reads_live_and_saved_sessions_without_sending_a_second_turn() -> anyhow::Result<()> {
    use fastvibe_core::{
        ReasoningLevel,
        harness::context::ContextSource,
        repository::{ContextKey, ContextSnapshot, MessageRepository, Repository},
    };
    let fixture = Fixture::new();
    let driver = ClaudeCodeHarness {
        executable: fixture.0.join("fake-cli").to_string_lossy().into_owned(),
    };
    let db = fixture.0.join("context.db");
    let repo = Repository::open(&db)?;
    let project = repo.add_project(fixture.0.clone())?;
    let session = repo.create_session(project)?;
    repo.selection(
        session,
        driver.id(),
        "chosen".into(),
        ReasoningLevel::Default,
    )?;
    let prepared = repo.prepare(session, "context report")?;
    let run = driver.run(prepared.request);
    let mut measured = None;
    while let Ok(e) = run.events.recv_blocking() {
        if let AgentEvent::Protocol(wire) = &e {
            assert!(
                !wire.payload["response"]["request_id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("fastvibe-context-"))
            );
        }
        repo.apply(prepared.run_id, &e)?;
        if let AgentEvent::SessionReady(_) = e {
            let source = ContextSource::of(&repo.session(session)?).unwrap();
            assert_eq!(
                driver
                    .read_context(source.clone(), Some(&run))?
                    .recv_blocking()?
                    .unwrap_err(),
                "Report unavailable"
            );
            measured = Some(
                driver
                    .read_context(source, Some(&run))?
                    .recv_blocking()?
                    .map_err(anyhow::Error::msg)?,
            );
        }
    }
    let source = ContextSource::of(&repo.session(session)?).unwrap();
    let before = repo.session_view(session)?;
    let report = driver
        .read_context(source.clone(), None)?
        .recv_blocking()?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(Some(&report), measured.as_ref());
    assert_eq!((report.used, report.window), (80, 200));
    assert_eq!(
        report
            .parts
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Messages",
            "Memory Files",
            "Skills",
            "Autocompact buffer",
            "Free space",
            "Custom Agents"
        ]
    );
    assert_eq!(report.parts[1].items[0].name, "memory.md");
    assert_eq!(report.parts[2].items[0].tokens, 25);
    assert_eq!(report.parts[5].tokens, None);
    let mut snapshot = ContextSnapshot {
        sequence: before.cursor.sequence,
        requested_ms: 100,
        report,
        key: ContextKey {
            source,
            run: prepared.run_id,
            request_tokens: None,
            request_window: None,
            live: false,
        },
    };
    assert!(repo.save_context_snapshot(&snapshot)?);
    let mut late = snapshot.clone();
    late.requested_ms -= 1;
    late.report.used = 1;
    assert!(!repo.save_context_snapshot(&late)?);
    assert_eq!(repo.session_view(session)?, before);
    drop(repo);
    let repo = Repository::open(&db)?;
    assert_eq!(repo.context_snapshot(session)?.as_ref(), Some(&snapshot));
    assert_eq!(repo.session_view(session)?, before);
    let fork = repo.fork_session_through(session, prepared.run_id)?;
    assert!(repo.context_snapshot(fork)?.is_none());
    repo.selection(
        session,
        driver.id(),
        "other".into(),
        ReasoningLevel::Default,
    )?;
    assert!(!repo.save_context_snapshot(&snapshot)?);
    repo.selection(
        session,
        driver.id(),
        "chosen".into(),
        ReasoningLevel::Default,
    )?;
    repo.prepare(session, "another turn")?;
    snapshot.requested_ms += 1;
    assert!(!repo.save_context_snapshot(&snapshot)?);
    Ok(())
}

#[test]
fn selected_permissions_reach_native_thread_start_resume_and_turns() {
    for (mode, sandbox, kind, reviewer, policy) in [
        ("read-only", "read-only", "readOnly", "user", "on-request"),
        (
            "workspace-write",
            "workspace-write",
            "workspaceWrite",
            "user",
            "on-request",
        ),
        (
            "agent",
            "workspace-write",
            "workspaceWrite",
            "auto_review",
            "on-request",
        ),
        (
            "auto",
            "danger-full-access",
            "dangerFullAccess",
            "user",
            "never",
        ),
    ] {
        for resume in [false, true] {
            let f = Fixture::new();
            std::fs::write(f.0.join("capture-permissions"), []).unwrap();
            let mut req = f.request("permission settings");
            req.session_id = resume.then(|| "root".into());
            req.config
                .insert("approval_mode".into(), ConfigValue::String(mode.into()));
            let events = drain(f.run(HarnessId::Codex, req), false);
            assert!(matches!(
                events.last(),
                Some(AgentEvent::Finished {
                    state: RunState::Completed,
                    ..
                })
            ));
            let trace: Value =
                serde_json::from_slice(&std::fs::read(f.0.join("received.json")).unwrap()).unwrap();
            let start = &trace["start"]["params"];
            assert_eq!(
                trace["start"]["method"],
                if resume {
                    "thread/resume"
                } else {
                    "thread/start"
                }
            );
            assert_eq!(start["sandbox"], sandbox);
            let turn = &trace["turn"]["params"];
            for params in [start, turn] {
                assert_eq!(params["approvalsReviewer"], reviewer);
                assert_eq!(params["approvalPolicy"], policy);
            }
            assert_eq!(turn["sandboxPolicy"]["type"], kind);
            if kind != "dangerFullAccess" {
                assert_eq!(turn["sandboxPolicy"]["networkAccess"], false);
            }
        }
    }
}

#[test]
fn claude_review_plan_and_edit_modes_are_distinct_from_bypass() {
    for (mode, arg) in [
        ("ask", "default"),
        ("acceptEdits", "acceptEdits"),
        ("plan", "plan"),
        ("claude-auto", "auto"),
        ("auto", "bypassPermissions"),
    ] {
        let f = Fixture::new();
        std::fs::write(f.0.join("capture-permissions"), []).unwrap();
        let mut req = f.request("permission settings");
        req.config
            .insert("approval_mode".into(), ConfigValue::String(mode.into()));
        let events = drain(f.run(HarnessId::ClaudeCode, req), false);
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished {
                    state: RunState::Completed,
                    ..
                })
            ),
            "{mode}: {events:?}"
        );
        let trace: Value =
            serde_json::from_slice(&std::fs::read(f.0.join("received.json")).unwrap()).unwrap();
        let args = trace["argv"].as_array().unwrap();
        assert_eq!(
            args.iter().any(|a| a == "--dangerously-skip-permissions"),
            arg == "bypassPermissions"
        );
        let permission = args
            .windows(2)
            .find(|pair| pair[0] == "--permission-mode")
            .and_then(|pair| pair[1].as_str());
        assert_eq!(permission, (arg != "bypassPermissions").then_some(arg));
    }
}

#[test]
fn account_usage_queries_only_send_metadata_calls_in_the_selected_directory() {
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("check-plan-usage"), b"").unwrap();
    let executable = fixture.0.join("fake-cli").to_string_lossy().into_owned();
    let drivers: [Box<dyn Harness>; 2] = [
        Box::new(CodexHarness {
            executable: executable.clone(),
        }),
        Box::new(ClaudeCodeHarness { executable }),
    ];
    for driver in drivers {
        let report = driver
            .read_limits(Some(fixture.0.clone()))
            .unwrap()
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert_eq!(report.windows.len(), 1);
        assert_eq!(report.windows[0].used_percent, Some(41.));
    }
}
