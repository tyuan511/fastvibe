use fastvibe_app::{controller::Controller, presentation::RowKind};
use fastvibe_core::{
    ReasoningLevel, Role,
    harness::{model::*, registry::HarnessRegistry, *},
    repository::{MessageRepository, Repository},
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("fastvibe-ui-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[derive(Clone, Copy)]
enum Mode {
    Steer,
    Unacknowledged,
    Complete,
    Questions,
    ReviewPlan,
    GitChanges,
    LegacyRequests,
    Wait,
}
struct Sdk {
    id: HarnessId,
    mode: Mode,
    requests: Arc<Mutex<Vec<AgentRequest>>>,
}
impl Harness for Sdk {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            streaming: true,
            steering: matches!(self.mode, Mode::Steer | Mode::Unacknowledged),
            model_selection: true,
            questions: true,
            ..Default::default()
        }
    }
    fn model_catalog(&self) -> Vec<ModelSpec> {
        vec![ModelSpec {
            id: "test-model".into(),
            label: "Test model".into(),
            reasoning: vec!["high".into()],
            config_options: vec![
                ConfigOption {
                    id: "budget".into(),
                    label: "Budget".into(),
                    kind: ConfigOptionKind::Number,
                    options: vec![],
                    default: Some(ConfigValue::Number(10)),
                },
                ConfigOption {
                    id: "fast".into(),
                    label: "Fast".into(),
                    kind: ConfigOptionKind::Boolean,
                    options: vec![],
                    default: None,
                },
            ],
            ..Default::default()
        }]
    }
    fn supports_side_chat(&self) -> bool {
        true
    }
    fn side_question(&self, _: side_chat::SideQuestion) -> anyhow::Result<AgentRun> {
        Ok(AgentRun::spawn(|mut ctx| async move {
            ctx.events
                .send(AgentEvent::MessageUpsert {
                    key: "side".into(),
                    role: Role::Assistant,
                    kind: ContentKind::Text,
                    text: "side only".into(),
                    append: false,
                    final_: false,
                    state: RunState::Running,
                })
                .await?;
            ctx.cancelled().await;
            Ok((RunState::Stopped, None))
        }))
    }
    fn run(&self, request: AgentRequest) -> AgentRun {
        let directory = request.working_directory.clone();
        let repeat_pr =
            request.prompt.get(request.history_prefix_len..) == Some("Repeat pull request link");
        self.requests.lock().unwrap().push(request);
        let mode = self.mode;
        AgentRun::spawn(move |mut ctx| async move {
            ctx.emit(NormalizedEvent::root(Change::TextDelta {
                id: "first".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: "Hello".into(),
            }))
            .await?;
            ctx.emit(NormalizedEvent::root(Change::TextDelta {
                id: "first".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: " world".into(),
            }))
            .await?;
            let mut tool = ToolView::new("tool".into());
            tool.name = "read".into();
            tool.kind = ToolKind::Read;
            tool.status = ToolStatus::Completed;
            ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(tool))))
                .await?;
            let mut task = TaskView::new("task".into());
            task.title = Some("Child".into());
            task.state = TaskState::Completed;
            ctx.emit(NormalizedEvent::root(Change::Task(Box::new(task))))
                .await?;
            ctx.emit(NormalizedEvent {
                scope: Scope {
                    agent_id: Some("child".into()),
                    ..Default::default()
                },
                change: Change::Message(MessageView {
                    phase: None,
                    id: "first".into(),
                    role: Role::Assistant,
                    blocks: vec![ContentBlock::text("child text")],
                    state: RunState::Completed,
                    final_: true,
                }),
            })
            .await?;
            match mode {
                Mode::GitChanges => {
                    let mut tool = ToolView::new("git-command".into());
                    tool.name = "Terminal".into();
                    tool.kind = ToolKind::Command;
                    tool.status = ToolStatus::Running;
                    ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(tool.clone()))))
                        .await?;
                    if !repeat_pr {
                        git(&directory, &["switch", "-c", "review"])?;
                        for subject in ["First", "Second", "Third", "Fourth"] {
                            git(&directory, &["commit", "--allow-empty", "-m", subject])?;
                        }
                        git(&directory, &["push", "-u", "origin", "review"])?;
                    }
                    tool.status = ToolStatus::Completed;
                    tool.stdout = Some("Created https://github.com/example/demo/pull/7\n".into());
                    for _ in 0..2 {
                        ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(tool.clone()))))
                            .await?;
                    }
                }
                Mode::Questions => {
                    ctx.emit(NormalizedEvent::root(Change::Interaction(question())))
                        .await?;
                    let command = ctx.commands.recv().await?;
                    match command {
                        AgentCommand::Interact {
                            request_id,
                            response: InteractionResponse::Answers(answers),
                        } => {
                            anyhow::ensure!(
                                request_id == "question" && answers["color"] == ["blue"],
                                "wrong answer"
                            );
                        }
                        _ => anyhow::bail!("expected typed interaction"),
                    }
                    ctx.emit(NormalizedEvent::root(Change::InteractionResolved {
                        id: "question".into(),
                        state: InteractionState::Resolved,
                    }))
                    .await?;
                }
                Mode::ReviewPlan => {
                    for (index, text) in [
                        "# Plan\nRead input",
                        "# Plan\nValidate input",
                        "# Next task\nWrite tests",
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let id = format!("plan-{index}");
                        let request = HarnessRequest {
                            harness: HarnessId::ClaudeCode,
                            request_id: id.clone(),
                            wire_id: serde_json::json!(id),
                            method: "can_use_tool".into(),
                            kind: RequestKind::Permission,
                            params: serde_json::json!({"tool_name":"ExitPlanMode","input":{"plan":text}}),
                        };
                        ctx.emit(NormalizedEvent::root(Change::Interaction(
                            request.interaction(),
                        )))
                        .await?;
                        let expected = if index == 0 {
                            InteractionResponse::RevisePlan {
                                note: "Validate input before use".into(),
                            }
                        } else if index == 1 {
                            InteractionResponse::Choice("approve:acceptEdits".into())
                        } else {
                            InteractionResponse::Choice("approve".into())
                        };
                        anyhow::ensure!(
                            matches!(ctx.commands.recv().await?, AgentCommand::Interact {
                            request_id, response,
                        } if request_id == id && response == expected),
                            "wrong plan response"
                        );
                        ctx.emit(NormalizedEvent::root(Change::InteractionResolved {
                            id,
                            state: InteractionState::Resolved,
                        }))
                        .await?;
                        if index == 0 {
                            let mut exit = ToolView::new("rejected-plan".into());
                            exit.name = "ExitPlanMode".into();
                            exit.input = Some(serde_json::json!({"plan":text}));
                            exit.status = ToolStatus::Failed;
                            exit.error = Some("Permission denied".into());
                            ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(exit))))
                                .await?;
                        }
                    }
                }
                Mode::LegacyRequests => {
                    ctx.events
                        .send(AgentEvent::QuestionRequest {
                            request_id: "q".into(),
                            question: "Where?".into(),
                        })
                        .await?;
                    anyhow::ensure!(matches!(ctx.commands.recv().await?,
                        AgentCommand::QuestionResponse {request_id, answer}
                        if request_id == "q" && answer == "here"));
                    ctx.events
                        .send(AgentEvent::RequestResolved {
                            request_id: "q".into(),
                        })
                        .await?;
                    ctx.events
                        .send(AgentEvent::PermissionRequest {
                            request_id: "p".into(),
                            title: "Write?".into(),
                            details: None,
                        })
                        .await?;
                    anyhow::ensure!(matches!(ctx.commands.recv().await?,
                        AgentCommand::PermissionResponse {request_id, approved: false} if request_id == "p"));
                    ctx.events
                        .send(AgentEvent::RequestResolved {
                            request_id: "p".into(),
                        })
                        .await?;
                }
                Mode::Steer | Mode::Unacknowledged => {
                    let AgentCommand::Steer {
                        item_id, prompt, ..
                    } = ctx.commands.recv().await?
                    else {
                        anyhow::bail!("expected follow-up")
                    };
                    anyhow::ensure!(prompt == "follow-up");
                    if matches!(mode, Mode::Steer) {
                        ctx.events
                            .send(AgentEvent::SteerResult {
                                item_id,
                                outcome: SteerOutcome::Accepted,
                            })
                            .await?;
                    }
                }
                Mode::Wait => {
                    ctx.cancelled().await;
                    return Ok((RunState::Stopped, None));
                }
                Mode::Complete => {}
            }
            ctx.emit(NormalizedEvent::root(Change::Message(MessageView {
                phase: None,
                id: "last".into(),
                role: Role::Assistant,
                blocks: vec![ContentBlock::text("Done")],
                state: RunState::Completed,
                final_: true,
            })))
            .await?;
            Ok((RunState::Completed, None))
        })
    }
}
fn question() -> Interaction {
    Interaction {
        id: "question".into(),
        title: "Choose".into(),
        followup: None,
        reply: None,
        state: InteractionState::Pending,
        body: InteractionBody::Questions(vec![Question {
            id: "color".into(),
            title: None,
            text: "Color?".into(),
            options: vec![Choice {
                id: "blue".into(),
                label: "Blue".into(),
                description: None,
            }],
            multiple: false,
            allow_text: false,
            skippable: false,
            secret: false,
        }]),
    }
}
fn empty_workspace(mode: Mode) -> (Workspace, Controller, Arc<Mutex<Vec<AgentRequest>>>) {
    let dir = Workspace::new();
    let mut registry = HarnessRegistry::default();
    let requests = Arc::new(Mutex::new(vec![]));
    registry
        .register(Arc::new(Sdk {
            id: HarnessId::new("opencode-test").unwrap(),
            mode,
            requests: requests.clone(),
        }))
        .unwrap();
    let app = Controller::new(Repository::open(dir.0.join("state.db")).unwrap(), registry).unwrap();
    (dir, app, requests)
}
fn setup(mode: Mode) -> (Workspace, Controller, Arc<Mutex<Vec<AgentRequest>>>) {
    let (dir, mut app, requests) = empty_workspace(mode);
    app.add_project(dir.0.clone()).unwrap();
    app.new_session().unwrap();
    (dir, app, requests)
}
fn receive(rx: &async_channel::Receiver<AgentEvent>) -> AgentEvent {
    let start = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(event) => return event,
            Err(async_channel::TryRecvError::Closed) => panic!("unexpected closed event stream"),
            Err(_) => {}
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "mock harness timed out"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn git(dir: &std::path::Path, args: &[&str]) -> anyhow::Result<()> {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn tool_git_changes_keep_their_order_and_pr_link_after_reopen() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, project_display_rows};
    let (dir, mut app, _) = setup(Mode::GitChanges);
    let checkout = &dir.0;
    let origin = Workspace::new();
    git(&origin.0, &["init", "--bare"])?;
    git(checkout, &["init", "-b", "main"])?;
    git(
        checkout,
        &["config", "user.email", "fixture@example.invalid"],
    )?;
    git(checkout, &["config", "user.name", "FastVibe fixture"])?;
    git(checkout, &["config", "core.hooksPath", "/dev/null"])?;
    git(checkout, &["config", "commit.gpgsign", "false"])?;
    git(checkout, &["commit", "--allow-empty", "-m", "Initial"])?;
    git(
        checkout,
        &["remote", "add", "origin", origin.0.to_str().unwrap()],
    )?;
    git(checkout, &["push", "-u", "origin", "main"])?;
    git(checkout, &["remote", "set-head", "origin", "main"])?;

    let session = app.active().unwrap().id;
    let (run, rx) = app.submit("Create and publish a branch")?;
    drain(&mut app, run, &rx);
    let view = app.view.as_ref().unwrap();
    let git: Vec<_> = view.runs[0]
        .view
        .git_events
        .iter()
        .map(|event| &event.value)
        .collect();
    assert!(
        matches!(git.as_slice(), [
        GitEvent::Branch { branch },
        GitEvent::Commit { commits, more: 1 },
        GitEvent::Push { upstream, count: 4 },
        GitEvent::PullRequest { url }
    ] if branch == "review" && upstream == "origin/review"
        && commits.iter().map(|c| c.subject.as_str()).eq(["Fourth", "Third", "Second"])
        && commits.iter().all(|c| c.oid.len() >= 40)
        && url == "https://github.com/example/demo/pull/7"),
        "{git:?}"
    );
    let inline = project_display_rows(&app.timeline, Some(view));
    let first = inline
        .iter()
        .position(|r| matches!(r, DisplayRow::Git { .. }))
        .unwrap();
    assert!(matches!(inline[first - 1], DisplayRow::StepGroup { .. }));
    assert_eq!(
        inline[first..first + 4],
        (0..4)
            .map(|index| DisplayRow::Git { run_id: run, index })
            .collect::<Vec<_>>()
    );

    let registry = app.registry.clone();
    drop(app);
    let repo = Repository::open(checkout.join("state.db"))?;
    let mut reopened = Controller::new(repo, HarnessRegistry::default())?;
    reopened.registry = registry;
    assert_eq!(
        project_display_rows(&reopened.timeline, reopened.view.as_ref()),
        inline
    );
    let (repeat_run, rx) = reopened.submit("Repeat pull request link")?;
    drain(&mut reopened, repeat_run, &rx);
    let repeat = &reopened.view.as_ref().unwrap().runs[1].view;
    assert_eq!(repeat.state, Some(RunState::Completed));
    assert!(repeat.git_events.is_empty());
    let outputs = reopened.repo.session_outputs(session)?;
    assert_eq!(outputs.references.len(), 1);
    assert!(outputs.references[0].pull);
    assert_eq!(outputs.references[0].number, 7);

    // A read started by the first turn can finish while a later turn is displayed.
    let cursor = reopened.view.as_ref().unwrap().cursor;
    let mut rows = project_display_rows(&reopened.timeline, reopened.view.as_ref());
    reopened.receive(
        run,
        &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Git(
            GitEvent::PullRequest {
                url: "https://github.com/example/demo/pull/8".into(),
            },
        )))),
    )?;
    let (keep, updated) = reopened.transcript_update(Some(cursor), &rows);
    rows.truncate(keep);
    rows.extend(updated);
    assert_eq!(
        rows,
        project_display_rows(&reopened.timeline, reopened.view.as_ref())
    );
    let late = rows
        .iter()
        .position(|row| {
            *row == DisplayRow::Git {
                run_id: run,
                index: 4,
            }
        })
        .unwrap();
    assert!(
        rows[late + 1..]
            .iter()
            .any(|row| row.run_id() == repeat_run)
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn both_drivers_acknowledge_form_values_and_open_only_the_accepted_page_once() -> anyhow::Result<()>
{
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    for driver in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let exe = dir.0.join("fake-cli");
        std::fs::write(
            &exe,
            include_str!("../../fastvibe-core/tests/fixtures/fake_harness.py"),
        )?;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700))?;
        let executable = exe.to_str().unwrap().to_owned();
        let mut registry = HarnessRegistry::default();
        registry.register(if driver == HarnessId::Codex {
            Arc::new(CodexHarness { executable })
        } else {
            Arc::new(ClaudeCodeHarness { executable })
        })?;
        let db = dir.0.join("state.db");
        let mut app = Controller::new(Repository::open(&db)?, registry)?;
        app.add_project(dir.0.clone())?;
        let chat = app.new_session()?;
        app.choose(driver, "default".into(), ReasoningLevel::Default)?;
        let mut replay = app.repo.session_view(chat)?;
        let (run, rx) = app.submit("request information")?;
        let mut opened = Vec::new();
        loop {
            let event = receive(&rx);
            let pages = app.receive_live_batch(run, std::slice::from_ref(&event))?;
            if !pages.is_empty() {
                assert!(matches!(&event, AgentEvent::Normalized(e)
                    if matches!(&e.change, Change::InteractionReply{id,reply:InteractionReply::Choice(v)} if id == "831" && v == "open")));
                opened.extend(pages);
                assert!(
                    app.receive_live_batch(run, std::slice::from_ref(&event))?
                        .is_empty()
                );
            }
            match event {
                AgentEvent::RequestOpened(r) => {
                    let answer = match r.request_id.as_str() {
                        "830" => InteractionResponse::Form(BTreeMap::from([
                            ("days".into(), json!(["tue", "mon"])),
                            ("enabled".into(), json!(false)),
                            ("credential".into(), json!("PRIVATE_FORM_FIXTURE")),
                        ])),
                        "831" => InteractionResponse::Choice("open".into()),
                        "832" => InteractionResponse::Choice("decline".into()),
                        _ => unreachable!(),
                    };
                    app.respond(run, &r.request_id, answer)?;
                    assert!(
                        app.repo.session_view(chat)?.runs[0]
                            .view
                            .interactions
                            .last()
                            .unwrap()
                            .value
                            .reply
                            .is_none()
                    );
                }
                AgentEvent::Finished { state, error } => {
                    assert_eq!(state, RunState::Completed, "{driver:?}: {error:?}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(opened, ["https://example.invalid/visit"]);
        drop(app);
        let repo = Repository::open(db)?;
        let saved = repo.session_view(chat)?;
        loop {
            let page = repo.session_changes(replay.cursor, 3)?;
            for change in &page.changes {
                replay.apply(change)?;
            }
            if !page.has_more {
                break;
            }
        }
        assert_eq!(replay, saved);
        let mut before = i64::MAX;
        loop {
            let events = repo.recorded_events(chat, 0, before, 100)?;
            let Some(last) = events.last() else { break };
            before = last.sequence;
            for record in events {
                assert!(!serde_json::to_string(&record.event)?.contains("PRIVATE_FORM_FIXTURE"));
            }
        }
        let rows = &saved.runs[0].view.interactions;
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].value.reply,
            Some(InteractionReply::Answers(BTreeMap::from([
                (
                    "days".into(),
                    AnswerRecord::Visible(vec!["Tuesday".into(), "Monday".into()])
                ),
                ("enabled".into(), AnswerRecord::Visible(vec!["否".into()])),
                ("credential".into(), AnswerRecord::Private)
            ])))
        );
        assert_eq!(
            rows[2].value.reply,
            Some(InteractionReply::Choice("decline".into()))
        );
        assert!(
            rows.iter()
                .all(|r| r.value.state == InteractionState::Resolved)
        );
        let InteractionBody::Form { page, .. } = &rows[1].value.body else {
            panic!()
        };
        assert_eq!(
            page.as_ref().map(|p| p.completed),
            (driver == HarnessId::ClaudeCode).then_some(true)
        );
    }
    Ok(())
}
fn drain(app: &mut Controller, id: Uuid, rx: &async_channel::Receiver<AgentEvent>) {
    loop {
        let e = receive(rx);
        let done = matches!(e, AgentEvent::Finished { .. });
        app.receive(id, &e).unwrap();
        if done {
            break;
        }
    }
}

#[test]
fn typed_resolution_and_withdrawal_route_only_the_local_page_intent() -> anyhow::Result<()> {
    let (_dir, mut app, _) = setup(Mode::Wait);
    let (run, rx) = app.submit("visit")?;
    let notify = |change| AgentEvent::Normalized(Box::new(NormalizedEvent::root(change)));
    for (id, outcome) in [
        ("first", InteractionState::Cancelled),
        ("second", InteractionState::Resolved),
    ] {
        let request = Interaction {
            id: id.into(),
            title: "Visit".into(),
            reply: None,
            followup: None,
            state: InteractionState::Pending,
            body: InteractionBody::Form {
                server: Some("calendar".into()),
                message: None,
                page: None,
                fields: vec![],
                url: Some(format!("https://example.invalid/{id}")),
                supported: true,
            },
        };
        app.receive(run, &notify(Change::Interaction(request)))?;
        app.respond(run, id, InteractionResponse::Choice("open".into()))?;
        let resolution = notify(Change::InteractionResolved {
            id: id.into(),
            state: outcome.clone(),
        });
        let urls = app.receive_live_batch(run, std::slice::from_ref(&resolution))?;
        assert_eq!(
            urls,
            if outcome == InteractionState::Resolved {
                vec!["https://example.invalid/second"]
            } else {
                vec![]
            }
        );
        assert!(
            app.receive_live_batch(run, &[resolution])
                .is_ok_and(|urls| urls.is_empty())
        );
        let view = app.view.as_ref().unwrap();
        let row = view.runs[0].view.interactions.last().unwrap();
        assert_eq!(
            row.value.reply.is_some(),
            outcome == InteractionState::Resolved
        );
    }
    app.stop(run)?;
    drain(&mut app, run, &rx);
    Ok(())
}
#[test]
fn first_prompt_from_an_empty_workspace_runs_in_its_own_folder() -> anyhow::Result<()> {
    let (dir, mut app, requests) = empty_workspace(Mode::Complete);
    assert!(app.snapshot.projects.is_empty());
    let first = app.new_session()?;
    app.save_draft(first, "hello".into())?;
    let (run, rx) = app.submit("hello")?;
    drain(&mut app, run, &rx);
    let cwd = requests.lock().unwrap()[0].working_directory.clone();
    assert!(cwd.is_dir());
    assert_eq!(app.repo.run_directory(run)?.as_ref(), Some(&cwd));
    let second = app.new_session()?;
    assert_ne!(app.repo.session(second)?.working_directory, cwd);
    assert!(app.repo.recent_projects()?.is_empty());
    app.select_session(first)?;
    drop(app);
    let reopened = Controller::new(
        Repository::open(dir.0.join("state.db"))?,
        HarnessRegistry::default(),
    )?;
    let chat = reopened.active().unwrap();
    assert_eq!(chat.id, first);
    assert_eq!(chat.working_directory, cwd);
    assert_eq!(chat.state, RunState::Completed);
    assert!(reopened.timeline.iter().any(|r| r.kind == RowKind::Message));
    Ok(())
}
#[test]
fn project_selection_session_creation_and_drafts_survive_switches() {
    let (dir, mut app, _) = setup(Mode::Complete);
    let project = app.snapshot.active_project.unwrap();
    let first = app.active().unwrap().id;
    app.save_draft(first, "first draft".into()).unwrap();
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "test-model".into(),
        ReasoningLevel::High,
    )
    .unwrap();
    let second = app.new_session().unwrap();
    assert_eq!(app.active().unwrap().model, "test-model");
    assert_eq!(app.active().unwrap().reasoning, ReasoningLevel::High);
    app.save_draft(second, "second draft".into()).unwrap();
    app.select_session(first).unwrap();
    assert_eq!(app.active().unwrap().draft, "first draft");
    // A queued old-input edit has its own owner, independent of active selection.
    app.save_draft(second, "late second edit".into()).unwrap();
    assert_eq!(app.active().unwrap().draft, "first draft");
    assert_eq!(app.add_project(dir.0.join(".")).unwrap(), project);
    assert_eq!(app.snapshot.projects.len(), 1);
    assert!(app.snapshot.active_session.is_none());
    app.select_session(second).unwrap();
    assert_eq!(app.active().unwrap().draft, "late second edit");
}
#[test]
fn generic_harness_streams_live_and_reloading_does_not_duplicate_text() {
    let (_dir, mut app, requests) = setup(Mode::Complete);
    let session = app.active().unwrap().id;
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "test-model".into(),
        ReasoningLevel::High,
    )
    .unwrap();
    app.save_draft(session, "hello".into()).unwrap();
    let (id, rx) = app.submit("hello").unwrap();
    assert!(app.active().unwrap().state.is_active());
    assert!(app.active().unwrap().draft.is_empty());
    let event = receive(&rx);
    app.receive(id, &event).unwrap();
    assert!(
        app.active().unwrap().state.is_active(),
        "run must not be interrupted by opening a repository"
    );
    drain(&mut app, id, &rx);
    assert_eq!(app.active().unwrap().state, RunState::Completed);
    assert!(app.running().is_empty());
    let before = app.view.clone();
    let order = app.timeline.clone();
    app.reload_selection().unwrap();
    assert_eq!(app.view, before);
    assert_eq!(app.timeline, order);
    let view = &app.view.as_ref().unwrap().runs[0].view;
    assert_eq!(view.messages.len(), 4);
    assert_eq!(
        view.messages[1].value.blocks,
        [ContentBlock::text("Hello world")]
    );
    assert_eq!(view.messages[2].scope.agent_id.as_deref(), Some("child"));
    let rows = &app.timeline;
    let first = rows
        .iter()
        .position(|r| r.kind == RowKind::Message && r.index == 1)
        .unwrap();
    let tool = rows.iter().position(|r| r.kind == RowKind::Tool).unwrap();
    let last = rows
        .iter()
        .position(|r| r.kind == RowKind::Message && r.index == 3)
        .unwrap();
    assert!(first < tool && tool < last);
    let requests = requests.lock().unwrap();
    assert_eq!(requests[0].reasoning.as_deref(), Some("high"));
    assert_eq!(requests[0].model.as_deref(), Some("test-model"));
}
#[test]
fn background_events_do_not_replace_visible_session_or_draft_and_stop_settles() {
    let (_dir, mut app, _) = setup(Mode::Wait);
    let first = app.active().unwrap().id;
    let (id, rx) = app.submit("work").unwrap();
    assert!(
        app.choose(
            HarnessId::new("opencode-test").unwrap(),
            "other".into(),
            ReasoningLevel::Default
        )
        .is_err()
    );
    assert!(app.submit("duplicate").is_err());
    let second = app.new_session().unwrap();
    app.save_draft(second, "keep me".into()).unwrap();
    let event = receive(&rx);
    app.receive(id, &event).unwrap();
    assert_eq!(app.active().unwrap().id, second);
    assert_eq!(app.active().unwrap().draft, "keep me");
    assert!(app.view.as_ref().unwrap().runs.is_empty());
    app.select_session(first).unwrap();
    app.stop(id).unwrap();
    assert!(app.running()[&id].stopping);
    drain(&mut app, id, &rx);
    assert_eq!(app.active().unwrap().state, RunState::Stopped);
    assert!(app.running().is_empty());
}
#[test]
fn questions_validate_dispatch_once_and_wait_for_backend_confirmation() {
    let (dir, mut app, _) = setup(Mode::Questions);
    let (id, rx) = app.submit("question").unwrap();
    loop {
        let event = receive(&rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        app.receive(id, &event).unwrap();
        if opened {
            break;
        }
    }
    assert_eq!(app.active().unwrap().state, RunState::Waiting);
    let wrong =
        InteractionResponse::Answers(BTreeMap::from([("color".into(), vec!["red".into()])]));
    assert!(app.respond(id, "question", wrong).is_err());
    assert!(app.running()[&id].submitted.is_empty());
    let answer =
        InteractionResponse::Answers(BTreeMap::from([("color".into(), vec!["blue".into()])]));
    app.respond(id, "question", answer.clone()).unwrap();
    assert!(app.respond(id, "question", answer).is_err());
    assert_eq!(
        app.view.as_ref().unwrap().runs[0].view.interactions[0]
            .value
            .state,
        InteractionState::Pending
    );
    drain(&mut app, id, &rx);
    assert_eq!(
        app.view.as_ref().unwrap().runs[0].view.interactions[0]
            .value
            .state,
        InteractionState::Resolved
    );
    assert!(
        app.respond(id, "question", InteractionResponse::Cancel)
            .is_err()
    );
    let expected = InteractionReply::Answers(BTreeMap::from([(
        "color".into(),
        AnswerRecord::Visible(vec!["Blue".into()]),
    )]));
    let saved = &app.view.as_ref().unwrap().runs[0].view.interactions[0]
        .value
        .reply;
    assert_eq!(saved.as_ref(), Some(&expected));
    drop(app);
    let reopened = Controller::new(
        Repository::open(dir.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    let replay = &reopened.view.as_ref().unwrap().runs[0].view.interactions[0].value;
    assert_eq!(replay.state, InteractionState::Resolved);
    assert_eq!(replay.reply.as_ref(), Some(&expected));
}

#[test]
fn plan_feedback_is_replayed_and_approval_starts_a_new_revision_chain() {
    use fastvibe_app::presentation::{
        DisplayRow, PlanDecision, PlanRevision, StepItem, plan_revision, project_display_rows,
    };

    let (dir, mut app, _) = setup(Mode::ReviewPlan);
    let (run, rx) = app.submit("Plan the work").unwrap();
    for index in 0..3 {
        let request_id = format!("plan-{index}");
        loop {
            let event = receive(&rx);
            let opened = matches!(&event, AgentEvent::Normalized(event) if
                matches!(&event.change, Change::Interaction(request) if request.id == request_id));
            app.receive(run, &event).unwrap();
            if opened {
                break;
            }
        }
        let revision = plan_revision(app.view.as_ref().unwrap(), run, &request_id);
        assert_eq!(
            revision,
            if index == 1 {
                PlanRevision {
                    number: 2,
                    previous: Some("# Plan\nRead input"),
                }
            } else {
                PlanRevision::default()
            }
        );
        let response = if index == 0 {
            InteractionResponse::RevisePlan {
                note: "Validate input before use".into(),
            }
        } else if index == 1 {
            InteractionResponse::Choice("approve:acceptEdits".into())
        } else {
            InteractionResponse::Choice("approve".into())
        };
        app.respond(run, &request_id, response).unwrap();
    }
    drain(&mut app, run, &rx);
    drop(app);
    let reopened = Controller::new(
        Repository::open(dir.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    let session = reopened.view.as_ref().unwrap();
    let tools = &session.runs[0].view.tools;
    let rejected = tools
        .iter()
        .position(|tool| tool.value.id == "rejected-plan")
        .unwrap();
    assert!(
        !project_display_rows(&reopened.timeline, Some(session))
            .iter()
            .any(|row| {
                matches!(row, DisplayRow::StepGroup {items, ..} if items.iter().any(|item| {
                    matches!(item, StepItem::Tool {index, ..} if *index == rejected)
                }))
            })
    );
    assert_eq!(
        PlanDecision::of(&session.runs[0].view.interactions[0].value),
        PlanDecision::Continue(Some("Validate input before use"))
    );
    assert_eq!(
        plan_revision(session, run, "plan-1"),
        PlanRevision {
            number: 2,
            previous: Some("# Plan\nRead input")
        }
    );
    assert_eq!(
        plan_revision(session, run, "plan-2"),
        PlanRevision::default()
    );
    assert_eq!(
        PlanDecision::of(&session.runs[0].view.interactions[1].value),
        PlanDecision::Approved(Some(
            fastvibe_core::harness::approval::ApprovalMode::AcceptEdits
        ))
    );
}
#[test]
fn failures_preserve_draft_and_disconnection_is_recorded() {
    let (_dir, mut app, _) = setup(Mode::Wait);
    let session = app.active().unwrap().id;
    app.save_draft(session, "keep".into()).unwrap();
    assert!(app.submit("  ").is_err());
    assert_eq!(app.active().unwrap().draft, "keep");
    app.repo
        .selection(
            session,
            HarnessId::new("not-installed").unwrap(),
            "default".into(),
            ReasoningLevel::Default,
        )
        .unwrap();
    app.reload_selection().unwrap();
    assert!(app.submit("keep").is_err());
    assert_eq!(app.active().unwrap().draft, "keep");
    assert!(app.view.as_ref().unwrap().runs.is_empty());
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "default".into(),
        ReasoningLevel::Default,
    )
    .unwrap();
    let (id, _rx) = app.submit("keep").unwrap();
    app.disconnected(id).unwrap();
    assert_eq!(app.active().unwrap().state, RunState::Failed);
    assert_eq!(
        app.view.as_ref().unwrap().runs[0].view.error.as_deref(),
        Some("连接意外中断，本轮未完成")
    );
}
#[test]
fn startup_recovers_unfinished_runs_and_old_pending_interactions() {
    let (dir, mut app, _) = setup(Mode::Questions);
    let (id, rx) = app.submit("hello").unwrap();
    loop {
        let event = receive(&rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        app.receive(id, &event).unwrap();
        if opened {
            break;
        }
    }
    // Real startup, not a second connection on every send.
    drop(rx);
    drop(app);
    let recovered = Controller::new(
        Repository::open(dir.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    assert_eq!(recovered.active().unwrap().state, RunState::Interrupted);
    assert_eq!(
        recovered.view.as_ref().unwrap().runs[0].view.interactions[0]
            .value
            .state,
        InteractionState::Interrupted
    );
    assert!(recovered.running().is_empty());
}
#[test]
fn discovery_failures_keep_fallback_catalog_and_success_clears_error() {
    let (_dir, mut app, _) = setup(Mode::Complete);
    let id = app.active().unwrap().harness;
    let models = app.catalogs()[&id].clone();
    app.catalog_result(id, Err("offline".into()));
    assert_eq!(app.catalogs()[&id], models);
    assert_eq!(app.catalog_errors()[&id], "offline");
    app.catalog_result(id, Ok(vec![]));
    assert!(app.catalog_errors().is_empty());
    assert!(app.catalogs()[&id].is_empty());
}
#[test]
fn late_events_after_finished_are_ignored() {
    let (_dir, mut app, _) = setup(Mode::Complete);
    let (id, rx) = app.submit("hello").unwrap();
    drain(&mut app, id, &rx);
    let before = app.view.clone();
    app.repo
        .apply(
            id,
            &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Notice {
                retry: None,
                level: NoticeLevel::Error,
                text: "late".into(),
            }))),
        )
        .unwrap();
    app.refresh().unwrap();
    assert_eq!(app.view, before);
}
#[test]
fn model_configuration_is_validated_persisted_inherited_and_sent_to_generic_sdk() {
    let (dir, mut app, requests) = setup(Mode::Complete);
    let session = app.active().unwrap().id;
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "test-model".into(),
        ReasoningLevel::High,
    )
    .unwrap();
    assert!(
        app.configure(
            session,
            BTreeMap::from([("budget".into(), ConfigValue::String("bad".into()))])
        )
        .is_err()
    );
    assert!(
        app.configure(
            session,
            BTreeMap::from([("unknown".into(), ConfigValue::Number(20))])
        )
        .is_err()
    );
    app.configure(
        session,
        BTreeMap::from([("budget".into(), ConfigValue::Number(20))]),
    )
    .unwrap();
    app.set_approval_mode(session, "ask").unwrap();
    assert!(app.set_model_toggle(session, "budget", true).is_err());
    app.set_model_toggle(session, "fast", true).unwrap();
    let (id, rx) = app.submit("configured").unwrap();
    assert!(app.configure(session, BTreeMap::new()).is_err());
    drain(&mut app, id, &rx);
    assert_eq!(
        requests.lock().unwrap()[0].config["budget"],
        ConfigValue::Number(20)
    );
    assert_eq!(
        requests.lock().unwrap()[0].config["fast"],
        ConfigValue::Bool(true)
    );
    let second = app.new_session().unwrap();
    assert_eq!(
        app.active().unwrap().config["budget"],
        ConfigValue::Number(20)
    );
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "default".into(),
        ReasoningLevel::Default,
    )
    .unwrap();
    assert_eq!(
        app.active().unwrap().config,
        BTreeMap::from([("approval_mode".into(), ConfigValue::String("ask".into()))])
    );
    app.choose(
        HarnessId::new("opencode-test").unwrap(),
        "test-model".into(),
        ReasoningLevel::Default,
    )
    .unwrap();
    let (id, rx) = app.submit("default config").unwrap();
    drain(&mut app, id, &rx);
    assert_eq!(
        requests.lock().unwrap()[1].config["budget"],
        ConfigValue::Number(10)
    );
    app.select_session(session).unwrap();
    drop(app);
    let reopened = Controller::new(
        Repository::open(dir.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    assert_eq!(
        reopened.active().unwrap().config["budget"],
        ConfigValue::Number(20)
    );
    assert_ne!(reopened.active().unwrap().id, second);
}
#[test]
fn rename_archive_restore_preserves_session_history_and_rejects_running_archive() {
    let (_dir, mut app, _) = setup(Mode::Wait);
    let session = app.active().unwrap().id;
    let project = app.snapshot.active_project.unwrap();
    app.repo.rename(session, false, "Design").unwrap();
    app.refresh().unwrap();
    assert_eq!(app.active().unwrap().title, "Design");
    let (id, rx) = app.submit("hello").unwrap();
    assert!(app.repo.archive(session, false, true).is_err());
    assert!(app.repo.archive(project, true, true).is_err());
    app.stop(id).unwrap();
    drain(&mut app, id, &rx);
    app.repo.archive(session, false, true).unwrap();
    app.reload_selection().unwrap();
    assert!(app.active().is_none());
    app.repo.archive(session, false, false).unwrap();
    app.select_session(session).unwrap();
    assert_eq!(app.active().unwrap().title, "Design");
    assert!(!app.view.as_ref().unwrap().runs.is_empty());
}

#[test]
fn two_sessions_can_wait_on_the_same_request_id_without_cross_talk() {
    let (_dir, mut app, _) = setup(Mode::Questions);
    let first_session = app.active().unwrap().id;
    let (first, first_rx) = app.submit("first").unwrap();
    loop {
        let event = receive(&first_rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        app.receive(first, &event).unwrap();
        if opened {
            break;
        }
    }
    let second_session = app.new_session().unwrap();
    let (second, second_rx) = app.submit("second").unwrap();
    loop {
        let event = receive(&second_rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        app.receive(second, &event).unwrap();
        if opened {
            break;
        }
    }
    let response =
        InteractionResponse::Answers(BTreeMap::from([("color".into(), vec!["blue".into()])]));
    app.respond(first, "question", response.clone()).unwrap();
    drain(&mut app, first, &first_rx);
    assert_eq!(app.active().unwrap().id, second_session);
    assert_eq!(app.active().unwrap().state, RunState::Waiting);
    assert!(app.running()[&second].submitted.is_empty());
    app.respond(second, "question", response).unwrap();
    drain(&mut app, second, &second_rx);
    app.select_session(first_session).unwrap();
    assert_eq!(app.active().unwrap().state, RunState::Completed);
    assert_eq!(
        app.view.as_ref().unwrap().runs[0].view.interactions[0]
            .value
            .state,
        InteractionState::Resolved
    );
}

#[test]
fn native_request_resolution_clears_the_outstanding_response_guard() {
    let (_dir, mut app, _) = setup(Mode::Questions);
    let (id, rx) = app.submit("question").unwrap();
    loop {
        let event = receive(&rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        app.receive(id, &event).unwrap();
        if opened {
            break;
        }
    }
    app.respond(
        id,
        "question",
        InteractionResponse::Answers(BTreeMap::from([("color".into(), vec!["blue".into()])])),
    )
    .unwrap();
    assert!(app.running()[&id].submitted.contains("question"));
    app.receive(
        id,
        &AgentEvent::RequestResolved {
            request_id: "question".into(),
        },
    )
    .unwrap();
    assert!(app.running()[&id].submitted.is_empty());
    drain(&mut app, id, &rx);
}

#[test]
fn pinning_persists_across_restart_and_archiving_clears_it() {
    let (dir, mut app, _) = setup(Mode::Complete);
    let session = app.active().unwrap().id;
    assert!(!app.active().unwrap().pinned);
    app.repo.pin_session(session, true).unwrap();
    app.refresh().unwrap();
    assert!(app.active().unwrap().pinned);
    assert!(
        app.repo
            .worker_connection()
            .unwrap()
            .session(session)
            .unwrap()
            .pinned
    );
    app.repo.archive(session, false, true).unwrap();
    assert!(app.repo.pin_session(session, false).is_err());
    app.repo.archive(session, false, false).unwrap();
    app.select_session(session).unwrap();
    drop(app);
    let repo = Repository::open(dir.0.join("state.db")).unwrap();
    assert!(!repo.session(session).unwrap().pinned);
    repo.pin_session(session, true).unwrap();
    assert!(
        Repository::open(dir.0.join("state.db"))
            .unwrap()
            .session(session)
            .unwrap()
            .pinned
    );
    repo.pin_session(session, false).unwrap();
    assert!(!repo.session(session).unwrap().pinned);
}

#[test]
fn native_streams_and_reopened_conversations_share_the_same_reply_rows() {
    use fastvibe_app::presentation::{DisplayRow, project_display_rows};
    use serde_json::json;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let repo = Repository::open(&db).unwrap();
        let project = repo.add_project(dir.0.clone()).unwrap();
        let session = repo.create_session(project).unwrap();
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)
            .unwrap();
        let run = repo.prepare(session, "hello").unwrap().run_id;
        let mut controller = Controller::new(repo, HarnessRegistry::default()).unwrap();
        let stream = |event| json!({"type":"stream_event","session_id":"thread","event":event});
        let frames = if harness == HarnessId::Codex {
            vec![
                json!({"method":"thread/started","params":{"thread":{"id":"thread"}}}),
                json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","itemId":"answer","delta":"Hi"}}),
                json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","itemId":"answer","delta":"!"}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"answer","type":"agentMessage","text":"Hi!"}}}),
            ]
        } else {
            vec![
                stream(json!({"type":"message_start","message":{"id":"answer"}})),
                stream(
                    json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Hi"}}),
                ),
                stream(
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"!"}}),
                ),
                json!({"type":"assistant","session_id":"thread","message":{"id":"answer","content":[{"type":"text","text":"Hi!"}]}}),
            ]
        };
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        for (index, frame) in frames.iter().enumerate() {
            let events = if harness == HarnessId::Codex {
                codex.parse(frame)
            } else {
                claude.parse(frame)
            };
            for e in events {
                controller.receive(run, &e).unwrap();
            }
            if index > 0 {
                let rows = project_display_rows(&controller.timeline, controller.view.as_ref());
                let [
                    DisplayRow::Message { .. },
                    DisplayRow::Message { parts, .. },
                    remainder @ ..,
                ] = rows.as_slice()
                else {
                    panic!("unexpected live conversation for {harness:?}: {rows:?}");
                };
                assert_eq!(parts.len(), 1);
                let msg =
                    &controller.view.as_ref().unwrap().runs[0].view.messages[parts[0].message];
                assert_eq!(msg.value.role, Role::Assistant);
                if index < 3 {
                    assert!(
                        remainder.is_empty(),
                        "streaming prose already signals activity"
                    );
                } else {
                    assert!(matches!(remainder, [DisplayRow::LiveTurn { .. }]));
                }
                assert_eq!(
                    msg.value.blocks,
                    [ContentBlock::text(if index == 1 { "Hi" } else { "Hi!" })]
                );
                assert_eq!(msg.scope.agent_id, None);
            }
        }
        controller
            .receive(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
            .unwrap();
        let rows = project_display_rows(&controller.timeline, controller.view.as_ref());
        assert!(matches!(
            &rows[..],
            [DisplayRow::Message { .. }, DisplayRow::Message { .. }]
        ));
        let snapshot = controller.view.clone();
        drop(controller);
        let reopened =
            Controller::new(Repository::open(&db).unwrap(), HarnessRegistry::default()).unwrap();
        assert_eq!(
            project_display_rows(&reopened.timeline, reopened.view.as_ref()),
            rows
        );
        assert_eq!(reopened.view, snapshot);
    }
}

#[test]
fn a_cut_short_answer_keeps_its_prose_and_one_explanation_on_replay() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow,
        ending::{Ending, ending},
        project_display_rows, reply_text,
    };
    use fastvibe_core::harness::ending::TurnEndReason::{OutputLimit, Refusal};
    use serde_json::json;
    let workspace = Workspace::new();
    let db = workspace.0.join("history.db");
    let repo = Repository::open(&db)?;
    let project = repo.add_project(workspace.0.clone())?;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    for (text, cause, expected) in [
        ("partial", "max_tokens", OutputLimit),
        ("", "refusal", Refusal),
    ] {
        let chat = app.repo.create_session(project)?;
        app.repo.selection(
            chat,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        let run = app.repo.prepare(chat, "go")?.run_id;
        let mut parser = ClaudeParser::default();
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        app.receive_batch(run,&parser.parse(&json!({"type":"result","session_id":"root","subtype":"success","result":text,"stop_reason":cause})))?;
        app.receive_batch(run,&parser.parse(&json!({"type":"result","session_id":"root","parent_tool_use_id":"tool","subtype":"success","stop_reason":"end_turn"})))?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let verify = |app: &Controller| {
            let view = app.view.as_ref().unwrap();
            let turn = &view.runs[0];
            assert_eq!(ending(turn), Some(Ending::Reported(expected)));
            let rows = project_display_rows(&app.timeline, Some(view));
            if text.is_empty() {
                assert!(matches!(rows.as_slice(), [DisplayRow::Message { .. }]));
            } else {
                assert!(matches!(
                    rows.as_slice(),
                    [
                        DisplayRow::Message { .. },
                        DisplayRow::Message { .. },
                        DisplayRow::Stopped { .. }
                    ]
                ));
                assert_eq!(reply_text(&rows, run, &turn.view), text);
            }
        };
        verify(&app);
        drop(app);
        app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        verify(&app);
    }
    Ok(())
}

#[test]
fn a_service_error_is_one_failure_in_both_transcripts_but_command_output_is_a_reply()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow, ending::credit_retry, event_label, project_display_rows,
    };
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("state.db");
    let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    let project = app.repo.add_project(dir.0.clone())?;
    let text = "Credit balance is too low";
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
        let chat = app.repo.create_session(project)?;
        app.repo
            .selection(chat, harness, "chosen".into(), ReasoningLevel::Default)?;
        let run = app.repo.prepare(chat, "go")?.run_id;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        let events = if harness == HarnessId::ClaudeCode {
            let mut parser = ClaudeParser::default();
            let mut frame = json!({"type":"assistant","session_id":"root","uuid":"a","error":"billing_error","message":{
                "id":"overloaded","model":"<synthetic>","content":[{"type":"text","text":text}]}});
            let batch = parser.parse(&frame);
            assert!(matches!(batch.as_slice(), [AgentEvent::Protocol(_)]));
            assert_eq!(event_label(&batch[0]), "运行错误");
            app.receive_batch(run, &batch)?;
            frame["agent_id"] = json!("background");
            frame["message"]["content"][0]["text"] = json!("child failed for another reason");
            app.receive_batch(run, &parser.parse(&frame))?;
            app.receive_batch(run, &parser.parse(&json!({"type":"result","session_id":"root","agent_id":"background","is_error":true})))?;
            assert!(matches!(
                project_display_rows(&app.timeline, app.view.as_ref()).as_slice(),
                [DisplayRow::Message { .. }, DisplayRow::LiveTurn { .. }]
            ));
            parser.parse(&json!({"type":"result","session_id":"root","subtype":"error_during_execution","is_error":true,"errors":[]}))
        } else {
            let mut parser = CodexParser::default();
            app.receive_batch(run, &parser.parse(&json!({"method":"error","params":{"threadId":"root","error":{"message":text},"willRetry":false}})))?;
            parser.parse(&json!({"method":"turn/completed","params":{"threadId":"root","turn":{"status":"failed","error":{"message":text}}}}))
        };
        let error = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::TurnCompleted {
                    state: RunState::Failed,
                    error,
                } => error.clone(),
                _ => None,
            })
            .unwrap();
        assert_eq!(error, text);
        app.receive_batch(run, &events)?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Failed,
                error: Some(error),
            },
        )?;
        let verify = |app: &Controller| -> anyhow::Result<()> {
            let view = app.view.as_ref().unwrap();
            assert!(
                matches!(project_display_rows(&app.timeline,Some(view)).as_slice(),
                [DisplayRow::Message{..},DisplayRow::Error{run_id}] if *run_id==run)
            );
            assert_eq!(
                credit_retry(app.active().unwrap(), view).map(|r| r.run_id),
                Some(run)
            );
            assert!(app.repo.session_outputs(chat)?.reply.is_none());
            Ok(())
        };
        verify(&app)?;
        drop(app);
        app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        verify(&app)?;
    }
    let chat = app.repo.create_session(project)?;
    app.repo.selection(
        chat,
        HarnessId::ClaudeCode,
        "default".into(),
        ReasoningLevel::Default,
    )?;
    let run = app.repo.prepare(chat, "/mcp")?.run_id;
    let mut parser = ClaudeParser::default();
    let answer = "No MCP servers are configured.";
    app.receive_batch(run,&parser.parse(&json!({"type":"assistant","session_id":"root","message":{"id":"m","model":"<synthetic>","content":[{"type":"text","text":answer}]}})))?;
    app.receive_batch(
        run,
        &parser.parse(
            &json!({"type":"result","session_id":"root","subtype":"success","result":answer}),
        ),
    )?;
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    assert_eq!(
        app.repo.session_outputs(chat)?.reply.as_deref(),
        Some(answer)
    );
    assert!(matches!(
        project_display_rows(&app.timeline, app.view.as_ref()).as_slice(),
        [DisplayRow::Message { .. }, DisplayRow::Message { .. }]
    ));
    Ok(())
}

#[test]
fn payment_failures_offer_retry_only_for_the_latest_turn_and_its_model() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow,
        ending::{Ending, credit_retry, ending},
        project_display_rows,
    };
    use fastvibe_core::harness::ending::TurnEndReason;
    use serde_json::json;
    let workspace = Workspace::new();
    let db = workspace.0.join("state.db");
    let repo = Repository::open(&db)?;
    let project = repo.add_project(workspace.0.clone())?;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
        let chat = app.repo.create_session(project)?;
        app.repo
            .selection(chat, harness, "chosen".into(), ReasoningLevel::Default)?;
        let run = app.repo.prepare(chat, "summarize")?.run_id;
        app.save_draft(chat, "unsent follow-up".into())?;
        let frame = if harness == HarnessId::Codex {
            CodexParser::default().parse(&json!({"method":"turn/completed","params":{"threadId":"t","turn":{"status":"failed","error":{"message":"Payment declined","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":402}}}}}}))
        } else {
            ClaudeParser::default().parse(&json!({"type":"result","session_id":"t","subtype":"success","is_error":true,"result":"Credit balance is too low"}))
        };
        let (state, error) = frame
            .iter()
            .find_map(|e| match e {
                AgentEvent::TurnCompleted { state, error } => Some((*state, error.clone())),
                _ => None,
            })
            .unwrap();
        app.receive_batch(run, &frame)?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state,
                error: error.clone(),
            },
        )?;
        let verify = |app: &Controller| {
            let session = app.active().unwrap();
            let view = app.view.as_ref().unwrap();
            let failed = credit_retry(session, view).unwrap();
            assert_eq!(failed.run_id, run);
            assert_eq!(
                ending(failed),
                Some(Ending::Reported(TurnEndReason::OutOfCredit))
            );
            assert_eq!(failed.view.error, error);
            assert!(
                matches!(project_display_rows(&app.timeline,Some(view)).as_slice(),
                [DisplayRow::Message{..},DisplayRow::Error{run_id}] if *run_id==run)
            );
        };
        verify(&app);
        drop(app);
        app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        verify(&app);
        app.repo
            .selection(chat, harness, "different".into(), ReasoningLevel::Default)?;
        app.refresh()?;
        assert!(credit_retry(app.active().unwrap(), app.view.as_ref().unwrap()).is_none());
        app.repo
            .selection(chat, harness, "chosen".into(), ReasoningLevel::Default)?;
        app.refresh()?;
        verify(&app);
        let retry = app.repo.prepare_retry(chat, run)?;
        assert_eq!(retry.request.prompt, "summarize");
        assert!(app.repo.prepare_retry(chat, run).is_err());
        app.receive(
            retry.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        assert!(credit_retry(app.active().unwrap(), app.view.as_ref().unwrap()).is_none());
        assert_eq!(app.active().unwrap().draft, "unsent follow-up");
    }
    Ok(())
}

#[test]
fn consecutive_greetings_with_different_thread_ids_stay_in_their_own_turns() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, display_message_blocks, project_display_rows};
    let workspace = Workspace::new();
    let db = workspace.0.join("history.db");
    let repo = Repository::open(&db)?;
    let project = repo.add_project(workspace.0.clone())?;
    let session = repo.create_session(project)?;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    let greeting = "Hi! What would you like to work on?";
    let mut turns = Vec::new();
    for legacy in [true, false] {
        let run = app.repo.prepare(session, "hello")?.run_id;
        let thread = Uuid::new_v4().to_string();
        app.receive(run, &AgentEvent::SessionReady(thread.clone()))?;
        // Older Codex records repeated the root thread ID in the agent field.
        let scope = Scope {
            session_id: Some(thread.clone()),
            agent_id: legacy.then_some(thread),
            ..Default::default()
        };
        app.receive_batch(
            run,
            &[
                AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope,
                    change: Change::Message(MessageView {
                        phase: Some(MessagePhase::FinalAnswer),
                        id: "answer".into(),
                        role: Role::Assistant,
                        blocks: vec![ContentBlock::text(greeting)],
                        state: RunState::Completed,
                        final_: true,
                    }),
                })),
                AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            ],
        )?;
        turns.push(run);
    }
    let verify = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        let rows = project_display_rows(&app.timeline, Some(view));
        assert_eq!(rows.len(), 4);
        assert_eq!(view.runs.len(), turns.len());
        for ((rows, turn), run_id) in rows.as_chunks::<2>().0.iter().zip(&view.runs).zip(&turns) {
            for (row, (role, text)) in rows
                .iter()
                .zip([(Role::User, "hello"), (Role::Assistant, greeting)])
            {
                let DisplayRow::Message {
                    run_id: owner,
                    parts,
                } = row
                else {
                    panic!("unexpected row {row:?}")
                };
                assert_eq!(owner, run_id);
                let msg = &turn.view.messages[parts[0].message];
                assert!(msg.scope.is_root(turn.view.remote_session_id.as_deref()));
                assert_eq!(msg.value.role, role);
                assert_eq!(
                    display_message_blocks(&turn.view, parts),
                    [ContentBlock::text(text)]
                );
            }
        }
    };
    verify(&app);
    drop(app);
    verify(&Controller::new(
        Repository::open(db)?,
        HarnessRegistry::default(),
    )?);
    Ok(())
}

#[test]
fn reported_phases_keep_their_prose_rows_and_copy_uses_the_final_reply() {
    use fastvibe_app::presentation::{DisplayRow, project_display_rows, reply_text};
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("history.db");
    let repo = Repository::open(&db).unwrap();
    let project = repo.add_project(dir.0.clone()).unwrap();
    let session = repo.create_session(project).unwrap();
    let run = repo.prepare(session, "check").unwrap().run_id;
    let mut controller = Controller::new(repo, HarnessRegistry::default()).unwrap();
    let mut parser = CodexParser::default();
    for (id, phase, text) in [
        ("working", "commentary", "Checking files"),
        ("partial", "partial_answer", "One result"),
        ("working-more", "commentary", "Checking output"),
        ("answer", "final_answer", "All done"),
    ] {
        for (method, payload) in [
            (
                "item/started",
                json!({"type":"agentMessage","id":id,"phase":phase,"text":""}),
            ),
            (
                "item/completed",
                json!({"type":"agentMessage","id":id,"text":text}),
            ),
        ] {
            let frame = json!({"method":method,"params":{"threadId":"root","item":payload}});
            for e in parser.parse(&frame) {
                controller.receive(run, &e).unwrap();
            }
        }
    }
    controller
        .receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
    let verify = |controller: &Controller| {
        let view = controller.view.as_ref().unwrap();
        let rows = project_display_rows(&controller.timeline, Some(view));
        let texts: Vec<_> = rows
            .iter()
            .map(|row| {
                let DisplayRow::Message { parts, .. } = row else {
                    panic!("unexpected {row:?}")
                };
                assert_eq!(parts.len(), 1);
                let part = parts[0];
                let ContentBlock::Text { text, .. } =
                    &view.runs[0].view.messages[part.message].value.blocks[part.block]
                else {
                    panic!()
                };
                text.as_str()
            })
            .collect();
        assert_eq!(
            texts,
            [
                "check",
                "Checking files",
                "One result",
                "Checking output",
                "All done"
            ]
        );
        assert_eq!(reply_text(&rows, run, &view.runs[0].view), "All done");
    };
    verify(&controller);
    drop(controller);
    verify(&Controller::new(Repository::open(db).unwrap(), HarnessRegistry::default()).unwrap());
}

#[test]
fn codex_and_claude_interleave_prose_and_work_identically_live_and_on_reopen() -> anyhow::Result<()>
{
    use fastvibe_app::presentation::{
        DisplayRow, StepItem, display_message_blocks, project_display_rows, reply_text,
    };
    use serde_json::json;

    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("history.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dir.0.clone())?;
        let chat = repo.create_session(project)?;
        repo.selection(chat, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(chat, "Check files")?.run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        let is_codex = harness == HarnessId::Codex;
        let assistant = |id, text, phase| {
            if is_codex {
                json!({"method":"item/completed","params":{"threadId":"root","item":{
                "type":"agentMessage","id":id,"text":text,"phase":phase}}})
            } else {
                json!({"type":"assistant","session_id":"root","message":{
                "id":id,"content":[{"type":"text","text":text}]}})
            }
        };
        let mut frames = vec![
            assistant("start", "Checking files", "commentary"),
            assistant("next", "Reading both files", "commentary"),
        ];
        for (id, cmd) in [("one", "cat one"), ("two", "cat two")] {
            if is_codex {
                frames.push(json!({"method":"item/completed","params":{
                    "threadId":"root","item":{"type":"commandExecution","id":id,"command":cmd,
                    "status":"completed","aggregatedOutput":"ok","exitCode":0}}}));
            } else {
                frames.extend([
                    json!({"type":"assistant","session_id":"root","message":{"id":format!("call-{id}"),
                        "content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":cmd}}]}}),
                    json!({"type":"user","session_id":"root","message":{"content":[
                        {"type":"tool_result","tool_use_id":id,"content":"ok"}]}}),
                ]);
            }
        }
        let answer_text = "Both files are valid\n  No edits needed";
        if is_codex {
            for delta in ["Both files are valid", "\n  ", "No edits needed"] {
                frames.push(json!({"method":"item/agentMessage/delta","params":{
                    "threadId":"root","itemId":"end","delta":delta}}));
            }
            frames.push(assistant("end", answer_text, "final_answer"));
        } else {
            frames.push(
                json!({"type":"assistant","session_id":"root","message":{"id":"end",
                "content":[{"type":"text","text":"Both files are valid"},
                {"type":"text","text":"\n  "},{"type":"text","text":"No edits needed"}]}}),
            );
        }
        for frame in frames {
            let events = if is_codex {
                codex.parse(&frame)
            } else {
                claude.parse(&frame)
            };
            for e in events {
                app.receive(run, &e)?;
            }
        }
        let check_rows = |app: &Controller, live| {
            let session = app.view.as_ref().unwrap();
            let view = &session.runs[0].view;
            let mut rows = project_display_rows(&app.timeline, Some(session));
            if live {
                assert_eq!(rows.pop(), Some(DisplayRow::LiveTurn { run_id: run }));
            }
            let [
                prompt,
                first,
                second,
                DisplayRow::StepGroup { items, .. },
                answer,
            ] = rows.as_slice()
            else {
                panic!("unexpected rows for {harness:?}: {rows:?}");
            };
            assert!(matches!(
                items.as_slice(),
                [
                    StepItem::Tool { index: 0, .. },
                    StepItem::Tool { index: 1, .. }
                ]
            ));
            for (row, role, text) in [
                (prompt, Role::User, "Check files"),
                (first, Role::Assistant, "Checking files"),
                (second, Role::Assistant, "Reading both files"),
                (answer, Role::Assistant, answer_text),
            ] {
                let DisplayRow::Message { parts, .. } = row else {
                    panic!("unexpected {row:?}")
                };
                assert_eq!(view.messages[parts[0].message].value.role, role);
                assert_eq!(
                    display_message_blocks(view, parts),
                    [ContentBlock::text(text)]
                );
            }
            assert_eq!(reply_text(&rows, run, view), answer_text);
            rows
        };
        let live = check_rows(&app, true);
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        assert_eq!(live, check_rows(&app, false));
        drop(app);
        let reopened = Controller::new(Repository::open(db)?, HarnessRegistry::default())?;
        assert_eq!(live, check_rows(&reopened, false));
    }
    Ok(())
}

#[test]
fn standalone_requests_use_the_same_cards_and_return_the_adapters_response() {
    let (_dir, mut app, _) = setup(Mode::LegacyRequests);
    let (id, rx) = app.submit("work").unwrap();
    loop {
        let e = receive(&rx);
        app.receive(id, &e).unwrap();
        match e {
            AgentEvent::QuestionRequest { request_id, .. } => app
                .respond(
                    id,
                    &request_id,
                    InteractionResponse::Answers(BTreeMap::from([(
                        "answer".into(),
                        vec!["here".into()],
                    )])),
                )
                .unwrap(),
            AgentEvent::PermissionRequest { request_id, .. } => app
                .respond(id, &request_id, InteractionResponse::Cancel)
                .unwrap(),
            AgentEvent::Finished { state, .. } => {
                assert_eq!(state, RunState::Completed);
                break;
            }
            _ => {}
        }
    }
    let interactions = &app.view.as_ref().unwrap().runs[0].view.interactions;
    assert_eq!(interactions.len(), 2);
    assert!(
        interactions
            .iter()
            .all(|i| i.value.state == InteractionState::Resolved)
    );
}

#[test]
fn repeated_greetings_stay_plain_messages_during_streaming_and_history_replay() -> anyhow::Result<()>
{
    use fastvibe_app::presentation::{DisplayRow, project_display_rows, writing_row};
    use serde_json::json;

    let visible = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        project_display_rows(&app.timeline, Some(view))
            .into_iter()
            .map(|row| {
                let DisplayRow::Message { run_id, parts } = row else {
                    panic!("unexpected row for a plain greeting: {row:?}")
                };
                let state = &view.runs.iter().find(|r| r.run_id == run_id).unwrap().view;
                assert_eq!(parts.len(), 1);
                let part = parts[0];
                let msg = &state.messages[part.message].value;
                let ContentBlock::Text { text, .. } = &msg.blocks[part.block] else {
                    panic!("expected plain text")
                };
                (msg.role, text.clone())
            })
            .collect::<Vec<_>>()
    };
    let writing = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        let rows = project_display_rows(&app.timeline, Some(view));
        view.runs
            .iter()
            .filter_map(|run| writing_row(&rows, run.run_id, &run.view))
            .collect::<Vec<_>>()
    };
    let full = "Hi! What would you like to work on?";
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        let project = app.repo.add_project(dir.0.clone())?;
        let session = app.repo.create_session(project)?;
        app.repo
            .selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        app.reload_selection()?;
        let mut expected = Vec::new();
        for _ in 0..2 {
            let run = app.repo.prepare(session, "hello")?.run_id;
            let thread = Uuid::new_v4().to_string();
            app.receive(run, &AgentEvent::SessionReady(thread.clone()))?;
            let (partial, finished) = if harness == HarnessId::Codex {
                let mut parser = CodexParser::default();
                (
                    parser.parse(&json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"itemId":"reply","delta":"Hi!"}})),
                    parser.parse(&json!({"method":"item/completed","params":{"threadId":thread,"item":{"id":"reply","type":"agentMessage","phase":"final_answer","text":full}}})),
                )
            } else {
                let mut parser = ClaudeParser::default();
                let mut start = parser.parse(&json!({"type":"stream_event","session_id":thread,"event":{"type":"message_start","message":{"id":"reply"}}}));
                start.extend(parser.parse(&json!({"type":"stream_event","session_id":thread,"event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Hi!"}}})));
                (start, parser.parse(&json!({"type":"assistant","session_id":thread,"message":{"id":"reply","content":[{"type":"text","text":full}]}})))
            };
            app.receive_batch(run, &partial)?;
            expected.push((Role::User, "hello".to_owned()));
            expected.push((Role::Assistant, "Hi!".to_owned()));
            assert_eq!(visible(&app), expected, "{harness:?} streaming");
            assert_eq!(
                writing(&app),
                vec![expected.len() - 1],
                "{harness:?} streaming caret"
            );
            assert_eq!(
                app.repo.session_outputs(session)?.reply.as_deref(),
                Some("Hi!")
            );
            app.receive_batch(run, &finished)?;
            app.receive(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )?;
            expected.last_mut().unwrap().1 = full.to_owned();
            assert_eq!(visible(&app), expected, "{harness:?} completion");
            assert!(writing(&app).is_empty());
        }
        drop(app);
        let reopened = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        assert_eq!(visible(&reopened), expected, "{harness:?} replay");
        assert!(writing(&reopened).is_empty());
        assert_eq!(
            reopened.repo.session_outputs(session)?.reply.as_deref(),
            Some(full)
        );
    }
    Ok(())
}

#[test]
fn announced_thoughts_survive_a_reused_index_and_render_in_order_after_reopening()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, StepItem, project_display_rows};
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("state.db");
    let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    let chat = app.new_session()?;
    let run = app.repo.prepare(chat, "think")?.run_id;
    let mut parser = CodexParser::default();
    let send = |app: &mut Controller, parser: &mut CodexParser, method: &str, params| {
        app.receive_batch(
            run,
            &parser.parse(&json!({"method":method, "params":params})),
        )
    };
    let visible = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        let messages = &view.runs[0].view.messages;
        project_display_rows(&app.timeline, Some(view))
            .into_iter()
            .flat_map(|r| match r {
                DisplayRow::StepGroup { items, .. } => items,
                _ => Vec::new(),
            })
            .filter_map(|step| match step {
                StepItem::Thinking {
                    message_index,
                    block_index,
                    ..
                } => match &messages[message_index].value.blocks[block_index] {
                    ContentBlock::Thinking { text, .. } => Some(text.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let part = json!({"threadId":"root","itemId":"thought","summaryIndex":0});
    for text in ["One", "Two"] {
        send(
            &mut app,
            &mut parser,
            "item/reasoning/summaryPartAdded",
            part.clone(),
        )?;
        let mut delta = part.clone();
        delta["delta"] = json!(text);
        send(
            &mut app,
            &mut parser,
            "item/reasoning/summaryTextDelta",
            delta,
        )?;
    }
    send(
        &mut app,
        &mut parser,
        "item/reasoning/textDelta",
        json!({"threadId":"root","itemId":"thought","contentIndex":0,"delta":"alternative detail"}),
    )?;
    send(
        &mut app,
        &mut parser,
        "item/reasoning/textDelta",
        json!({"threadId":"separate","itemId":"thought","contentIndex":0,"delta":"Independent"}),
    )?;
    assert_eq!(visible(&app), ["One", "Two", "Independent"]);
    let root_states = |app: &Controller| {
        app.view.as_ref().unwrap().runs[0]
            .view
            .messages
            .iter()
            .filter(|m| m.scope.session_id.as_deref() == Some("root"))
            .map(|m| m.value.state)
            .collect::<Vec<_>>()
    };
    assert_eq!(root_states(&app), [RunState::Completed, RunState::Running]);
    send(
        &mut app,
        &mut parser,
        "item/completed",
        json!({"threadId":"root","item":{"type":"reasoning","id":"thought","summary":["Two"],"content":[]}}),
    )?;
    assert_eq!(
        root_states(&app),
        [RunState::Completed, RunState::Completed]
    );
    assert_eq!(visible(&app), ["One", "Two", "Independent"]);
    send(
        &mut app,
        &mut parser,
        "item/completed",
        json!({"threadId":"root","item":{"type":"reasoning","id":"thought","summary":["One.","","Two."],"content":["alternative detail"]}}),
    )?;
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    assert_eq!(visible(&app), ["One.", "Two.", "Independent"]);
    drop(app);
    let reopened = Controller::new(Repository::open(db)?, HarnessRegistry::default())?;
    assert_eq!(visible(&reopened), ["One.", "Two.", "Independent"]);
    Ok(())
}

#[test]
fn native_checklists_share_header_progress_and_replay_observed_step_times() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow, PlanSummary, active_plan_summary, project_display_rows,
    };
    use serde_json::json;

    fn summary(app: &Controller) -> PlanSummary<'_> {
        active_plan_summary(app.view.as_ref().unwrap()).unwrap()
    }
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        let project = app.repo.add_project(dir.0.clone())?;
        let session = app.repo.create_session(project)?;
        app.repo
            .selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        app.reload_selection()?;
        let mut replay = app.repo.session_view(session)?;
        let run = app.repo.prepare(session, "work")?.run_id;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        let mut update = |app: &mut Controller,
                          id: &str,
                          steps: &[(&str, &str)]|
         -> anyhow::Result<()> {
            let events = if harness == HarnessId::Codex {
                let plan: Vec<_> = steps
                    .iter()
                    .map(|(step, status)| json!({"step":step,"status":status}))
                    .collect();
                codex.parse(&json!({"method":"turn/plan/updated","params":{"threadId":"root","turnId":"turn","explanation":"Two steps","plan":plan}}))
            } else {
                let todos: Vec<_> = steps.iter().map(|(content, status)| json!({"content":content,"status":if *status=="inProgress" {"in_progress"} else {status}})).collect();
                claude.parse(&json!({"type":"assistant","session_id":"root","message":{"id":id,"content":[{"type":"tool_use","id":id,"name":"TodoWrite","input":{"todos":todos}}]}}))
            };
            app.receive_batch(run, &events)?;
            let rows = project_display_rows(&app.timeline, app.view.as_ref());
            assert!(
                matches!(
                    rows.as_slice(),
                    [DisplayRow::Message { .. }, DisplayRow::LiveTurn { .. }]
                ),
                "{harness:?}: {rows:?}"
            );
            Ok(())
        };
        update(
            &mut app,
            "first",
            &[("Review", "pending"), ("Build", "inProgress")],
        )?;
        assert_eq!(
            (
                summary(&app).step,
                summary(&app).total,
                summary(&app).active_step
            ),
            (2, 2, Some("Build"))
        );
        assert!(summary(&app).plan.timings.is_empty());
        update(
            &mut app,
            "second",
            &[("Review", "inProgress"), ("Build", "completed")],
        )?;
        assert_eq!((summary(&app).step, summary(&app).completed), (1, 1));
        let started = summary(&app).plan.timings[&0];
        assert_eq!(started.finished_ms, None);
        assert!(!summary(&app).plan.timings.contains_key(&1));
        update(
            &mut app,
            "third",
            &[("Review", "inProgress"), ("Build", "completed")],
        )?;
        assert_eq!(summary(&app).plan.timings[&0], started);
        update(&mut app, "clear", &[])?;
        assert!(active_plan_summary(app.view.as_ref().unwrap()).is_none());
        assert!(
            app.repo
                .session_outputs(session)?
                .checklist
                .unwrap()
                .entries
                .is_empty()
        );
        update(&mut app, "fourth", &[("Review", "inProgress")])?;
        update(&mut app, "fifth", &[("Review", "completed")])?;
        let done = summary(&app).plan.timings[&0];
        assert!(done.finished_ms.unwrap() >= done.started_ms);
        assert!(summary(&app).visible_in_header());
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        assert!(!summary(&app).visible_in_header());
        loop {
            let page = app.repo.session_changes(replay.cursor, 4)?;
            for change in &page.changes {
                replay.apply(change)?;
            }
            if !page.has_more {
                break;
            }
        }
        assert_eq!(Some(&replay), app.view.as_ref());
        drop(app);
        let reopened = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        assert_eq!(summary(&reopened).plan.timings[&0], done);
        assert_eq!(
            reopened.repo.session_outputs(session)?.checklist.as_ref(),
            Some(summary(&reopened).plan)
        );
        assert!(!summary(&reopened).visible_in_header());
    }
    Ok(())
}

#[test]
fn a_streamed_proposal_keeps_its_body_and_the_previous_turns_unfinished_checklist()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, active_plan_summary, project_display_rows};
    use serde_json::json;
    let dir = Workspace::new();
    let mut app = Controller::new(Repository::memory()?, HarnessRegistry::default())?;
    let project = app.repo.add_project(dir.0.clone())?;
    let session = app.repo.create_session(project)?;
    app.repo.selection(
        session,
        HarnessId::Codex,
        "default".into(),
        ReasoningLevel::Default,
    )?;
    app.reload_selection()?;
    let first = app.repo.prepare(session, "start")?.run_id;
    let mut parser = CodexParser::default();
    app.receive(first, &AgentEvent::SessionReady("root".into()))?;
    app.receive_batch(first, &parser.parse(&json!({"method":"turn/plan/updated","params":{"threadId":"root","turnId":"first","plan":[{"step":"Review","status":"inProgress"}]}})))?;
    app.receive(
        first,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let second = app.repo.prepare(session, "plan")?.run_id;
    app.receive(second, &AgentEvent::SessionReady("root".into()))?;
    for (method, payload) in [
        (
            "turn/plan/updated",
            json!({"threadId":"worker","turnId":"sub","plan":[{"step":"Child work","status":"pending"}]}),
        ),
        (
            "item/started",
            json!({"threadId":"root","item":{"id":"proposal","type":"plan","text":""}}),
        ),
        (
            "item/plan/delta",
            json!({"threadId":"root","itemId":"proposal","delta":"# Design\n"}),
        ),
        (
            "item/plan/delta",
            json!({"threadId":"root","itemId":"proposal","delta":"Use a shared view."}),
        ),
        (
            "item/completed",
            json!({"threadId":"root","item":{"id":"proposal","type":"plan","text":""}}),
        ),
    ] {
        app.receive_batch(
            second,
            &parser.parse(&json!({"method":method,"params":payload})),
        )?;
    }
    let view = app.view.as_ref().unwrap();
    let header = active_plan_summary(view).unwrap();
    assert_eq!(header.active_step, Some("Review"));
    assert!(header.visible_in_header());
    let proposals: Vec<_> = project_display_rows(&app.timeline, Some(view))
        .into_iter()
        .filter_map(|row| match row {
            DisplayRow::Plan {
                run_id,
                source: fastvibe_app::presentation::ProposalSource::Plan(index),
            } => {
                assert_eq!(run_id, second);
                Some(&view.runs[1].view.plans[index].value)
            }
            _ => None,
        })
        .collect();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].text, "# Design\nUse a shared view.");
    assert!(proposals[0].final_);
    app.receive_batch(second, &parser.parse(&json!({"method":"turn/plan/updated","params":{"threadId":"root","turnId":"second","plan":[]}})))?;
    assert!(active_plan_summary(app.view.as_ref().unwrap()).is_none());
    Ok(())
}

#[test]
fn a_plan_submission_and_its_approval_share_one_readable_proposal() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow, PermissionPreview, StepItem, project_display_rows, tool_permission_preview,
    };
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("state.db");
    let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    let project = app.repo.add_project(dir.0.clone())?;
    let session = app.repo.create_session(project)?;
    app.repo.selection(
        session,
        HarnessId::ClaudeCode,
        "default".into(),
        ReasoningLevel::Default,
    )?;
    app.reload_selection()?;
    let run = app.repo.prepare(session, "Plan the change")?.run_id;
    app.receive(run, &AgentEvent::SessionReady("root".into()))?;
    let mut parser = ClaudeParser::default();
    let md = "# Design\n\n- Keep the two paths aligned.";
    let extra = json!([{"tool":"Bash","prompt":"run tests"}]);
    let input = json!({"plan":md,"allowedPrompts": extra});
    let submit = |id: &str| json!({"type":"assistant","session_id":"root","message":{"id":id,"content":[{"type":"tool_use","id":id,"name":"ExitPlanMode","input":input}]}});
    let outcomes = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        let state = &view.runs[0].view;
        let mut plans = 0;
        let mut approvals = 0;
        let mut failed = 0;
        for row in project_display_rows(&app.timeline, Some(view)) {
            match row {
                DisplayRow::Plan { source, .. } => {
                    assert_eq!(source.body(state), md);
                    plans += 1;
                }
                DisplayRow::Interaction { index, .. } => {
                    let InteractionBody::Permission { tool, input, .. } =
                        &state.interactions[index].value.body
                    else {
                        panic!()
                    };
                    let Some(PermissionPreview::Plan {
                        markdown,
                        additional_input,
                    }) = tool_permission_preview(tool.as_deref(), input.as_ref())
                    else {
                        panic!()
                    };
                    assert_eq!(markdown, md);
                    assert_eq!(
                        serde_json::from_str::<serde_json::Value>(&additional_input.unwrap())
                            .unwrap(),
                        json!({"allowedPrompts":extra})
                    );
                    approvals += 1;
                }
                DisplayRow::StepGroup { items, .. } => {
                    for item in items {
                        let StepItem::Tool { index, .. } = item else {
                            panic!()
                        };
                        assert_eq!(state.tools[index].value.status, ToolStatus::Failed);
                        failed += 1;
                    }
                }
                DisplayRow::Message { .. } | DisplayRow::LiveTurn { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        (plans, approvals, failed)
    };
    app.receive_batch(run, &parser.parse(&submit("first")))?;
    assert_eq!(outcomes(&app), (1, 0, 0));
    app.receive(
        run,
        &AgentEvent::RequestOpened(HarnessRequest {
            request_id: "review".into(),
            harness: HarnessId::ClaudeCode,
            kind: RequestKind::Permission,
            method: "can_use_tool".into(),
            wire_id: json!("review"),
            params: json!({"tool_use_id":"first","tool_name":"ExitPlanMode","input":input}),
        }),
    )?;
    assert_eq!(outcomes(&app), (0, 1, 0));
    app.receive(
        run,
        &AgentEvent::RequestResolved {
            request_id: "review".into(),
        },
    )?;
    app.receive_batch(run, &parser.parse(&json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":"first","content":"Plan accepted"}]}})))?;
    assert_eq!(outcomes(&app), (0, 1, 0));
    app.receive_batch(run, &parser.parse(&submit("second")))?;
    assert_eq!(outcomes(&app), (1, 1, 0));
    app.receive_batch(run, &parser.parse(&json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":"second","is_error":true,"content":"Plan not accepted"}]}})))?;
    assert_eq!(outcomes(&app), (0, 1, 1));
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    drop(app);
    let reopened = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    assert_eq!(outcomes(&reopened), (0, 1, 1));
    Ok(())
}

#[test]
fn native_execution_steps_and_unknown_events_project_equally_in_both_harnesses_and_on_reopen() {
    use fastvibe_app::presentation::{
        DisplayRow, StepIcon, StepItem, StepSummary, event_label, project_display_rows,
        task_display_name, tool_summary,
    };
    use serde_json::json;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let repo = Repository::open(&db).unwrap();
        let project = repo.add_project(dir.0.clone()).unwrap();
        let session = repo.create_session(project).unwrap();
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)
            .unwrap();
        let run = repo.prepare(session, "work").unwrap().run_id;
        let mut controller = Controller::new(repo, HarnessRegistry::default()).unwrap();
        let child = "941bf97c-6958-40e3-988c-10aaf7b61212";
        let frames = if harness == HarnessId::Codex {
            vec![
                json!({"method":"turn/plan/updated","params":{"threadId":"thread","plan":[{"step":"Check","status":"completed"}]}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"why","type":"reasoning","summary":["Thinking"]}}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"terminal","type":"commandExecution","command":"pwd","aggregatedOutput":"/tmp"}}}),
                json!({"method":"item/started","params":{"threadId":"thread","item":{"id":"worker-tool","type":"collabAgentToolCall","tool":"spawnAgent","prompt":"Review","receiverThreadIds":[child],"agentsStates":{(child):{"status":"running","message":"Reading"}}}}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"worker-tool","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","prompt":null,"receiverThreadIds":[child],"agentsStates":{}}}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"worker-update","type":"subAgentActivity","agentThreadId":child,"agentPath":"/root/reviewer"}}}),
                json!({"method":"future/feature","params":{"value":"opaque"}}),
                json!({"method":"item/completed","params":{"threadId":"thread","item":{"id":"final","type":"agentMessage","text":"Finished"}}}),
            ]
        } else {
            let assistant = |id: &str, content| json!({"type":"assistant","session_id":"thread","message":{"id":id,"content":content}});
            vec![
                assistant(
                    "plan",
                    json!([{"type":"tool_use","id":"todo","name":"TodoWrite","input":{"todos":[{"content":"Check","status":"completed"}]}}]),
                ),
                assistant("why", json!([{"type":"thinking","thinking":"Thinking"}])),
                assistant(
                    "command",
                    json!([{"type":"tool_use","id":"terminal","name":"Bash","input":{"command":"pwd"}}]),
                ),
                json!({"type":"user","session_id":"thread","message":{"id":"results","content":[{"type":"tool_result","tool_use_id":"terminal","content":"/tmp"}]}}),
                assistant(
                    "work",
                    json!([{"type":"tool_use","id":"worker-tool","name":"Agent","input":{"description":"Review"}}]),
                ),
                json!({"type":"system","subtype":"task_started","task_id":child,"tool_use_id":"worker-tool","description":"Review","session_id":"thread"}),
                json!({"type":"system","subtype":"task_progress","task_id":child,"summary":"Reading","session_id":"thread"}),
                json!({"type":"future_feature","session_id":"thread","value":"opaque"}),
                assistant("final", json!([{"type":"text","text":"Finished"}])),
            ]
        };
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        for frame in &frames {
            let events = if harness == HarnessId::Codex {
                codex.parse(frame)
            } else {
                claude.parse(frame)
            };
            for event in events {
                controller.receive(run, &event).unwrap();
            }
        }
        controller
            .receive(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
            .unwrap();
        let projected = |controller: &Controller| {
            let view = controller.view.as_ref().unwrap();
            let state = &view.runs[0].view;
            assert_eq!(
                state
                    .tasks
                    .iter()
                    .find(|t| t.value.id == child)
                    .unwrap()
                    .value
                    .summary
                    .as_deref(),
                Some("Reading")
            );
            let plan = fastvibe_app::presentation::active_plan_summary(view).unwrap();
            assert_eq!(plan.plan.entries[0].content, "Check");
            assert!(!plan.visible_in_header());
            let mut result = vec![];
            for row in project_display_rows(&controller.timeline, Some(view)) {
                match row {
                    DisplayRow::Message { parts, .. } => {
                        for part in parts {
                            if let ContentBlock::Text { text, .. } =
                                &state.messages[part.message].value.blocks[part.block]
                            {
                                result.push(text.clone());
                            }
                        }
                    }
                    DisplayRow::StepGroup { items, .. } => {
                        let latest = StepSummary::with_counts(state, &items, true, |_, _| None);
                        assert!(
                            latest.label.ends_with(" · Thinking"),
                            "{harness:?} {}",
                            latest.label
                        );
                        assert_eq!(
                            StepSummary::for_items(state, &items).latest_icons,
                            [
                                StepIcon::Thinking,
                                StepIcon::Tool(ToolKind::Command),
                                StepIcon::Tool(ToolKind::Agent)
                            ],
                            "{harness:?}"
                        );
                        for step in items {
                            result.push(match step {
                                StepItem::Thinking {
                                    message_index,
                                    block_index,
                                    ..
                                } => match &state.messages[message_index].value.blocks[block_index]
                                {
                                    ContentBlock::Thinking { text, .. } => text.clone(),
                                    _ => panic!("expected reasoning"),
                                },
                                StepItem::Tool { index, .. } => {
                                    tool_summary(&state.tools[index].value)
                                }
                                StepItem::Task { index, .. } => {
                                    task_display_name(&state.tasks[index].value)
                                        .unwrap()
                                        .to_owned()
                                }
                                step => panic!("unexpected step {step:?}"),
                            });
                        }
                    }
                    row => panic!("unexpected row {row:?}"),
                }
            }
            result
        };
        assert_eq!(
            projected(&controller),
            ["work", "Thinking", "执行命令 · pwd", "Review", "Finished"],
            "{harness:?}"
        );
        drop(controller);
        let reopened =
            Controller::new(Repository::open(&db).unwrap(), HarnessRegistry::default()).unwrap();
        assert_eq!(
            projected(&reopened),
            ["work", "Thinking", "执行命令 · pwd", "Review", "Finished"]
        );
        let records = reopened
            .repo
            .recorded_events(session, 0, i64::MAX, 100)
            .unwrap();
        assert!(records.iter().any(|r| matches!(&r.event, AgentEvent::Protocol(w) if w.name.starts_with("future") && event_label(&r.event)=="扩展事件")));
    }
}

#[test]
fn panes_run_two_sessions_and_keep_controlling_them_after_origin_closes() {
    let (_dir, mut main, requests) = setup(Mode::Wait);
    let first = main.active().unwrap().id;
    let (a, events_a) = main.submit("first").unwrap();
    let mut pane = main.for_pane(Uuid::new_v4()).unwrap();
    assert_eq!(pane.active_run().unwrap().0, a);
    assert!(pane.submit("duplicate").is_err());
    let second = pane.new_session().unwrap();
    let (b, events_b) = pane.submit("second").unwrap();
    assert_eq!(main.running_session(b), Some(second));
    assert_eq!(pane.running_session(a), Some(first));
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(main.active_run().unwrap().0, a);
    assert_eq!(pane.active_run().unwrap().0, b);

    pane.stop(a).unwrap();
    assert!(main.active_run().unwrap().1.stopping);
    assert!(!pane.active_run().unwrap().1.stopping);
    drain(&mut main, a, &events_a);
    drop(pane);
    assert!(main.repo.session(second).unwrap().state.is_active());
    main.stop(b).unwrap();
    drain(&mut main, b, &events_b);
    assert!(main.running().is_empty());
    assert_eq!(main.active().unwrap().id, first);
    assert_eq!(main.repo.session(second).unwrap().state, RunState::Stopped);
}

#[test]
fn panes_share_pending_response_guards_history_and_model_discovery() {
    let (_dir, mut main, _) = setup(Mode::Questions);
    let harness = main.active().unwrap().harness;
    main.catalog_result(harness, Err("offline".into()));
    let mut pane = main.for_pane(Uuid::new_v4()).unwrap();
    assert_eq!(pane.catalog_errors()[&harness], "offline");
    pane.catalog_result(harness, Ok(vec![]));
    assert!(main.catalog_errors().is_empty());
    assert!(main.catalogs()[&harness].is_empty());
    let (id, rx) = pane.submit("question").unwrap();
    loop {
        let event = receive(&rx);
        let opened = matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::Interaction(_)));
        // Simulate the window owning one receiver for both projections.
        main.receive(id, &event).unwrap();
        pane.refresh().unwrap();
        if opened {
            break;
        }
    }
    assert_eq!(main.view, pane.view);
    let answer =
        InteractionResponse::Answers(BTreeMap::from([("color".into(), vec!["blue".into()])]));
    main.respond(id, "question", answer.clone()).unwrap();
    assert!(pane.running()[&id].submitted.contains("question"));
    assert!(pane.respond(id, "question", answer).is_err());
    drain(&mut main, id, &rx);
    pane.reload_selection().unwrap();
    assert_eq!(main.view, pane.view);
    assert_eq!(main.timeline, pane.timeline);
    assert_eq!(pane.active().unwrap().state, RunState::Completed);
    assert!(pane.running().is_empty());
}

#[test]
fn worktree_switch_guard_outlives_pane_and_blocks_only_related_runs_and_directories() {
    let (dir, mut main, _) = setup(Mode::Wait);
    let root = dir.0.canonicalize().unwrap();
    let subfolder = root.join("src");
    std::fs::create_dir(&subfolder).unwrap();
    let session = main.snapshot.active_session.unwrap();
    main.set_working_directory(session, &subfolder).unwrap();
    let mut peer = main.for_pane(Uuid::new_v4()).unwrap();
    let independent = Workspace::new();
    let other_project = peer.add_project(independent.0.clone()).unwrap();
    let other_session = peer.new_session().unwrap();
    let (first, events) = main.submit("first").unwrap();
    use fastvibe_app::controller::GitActivity;
    let fetch = peer.begin_git_operation(&root, GitActivity::Fetch).unwrap();
    assert_eq!(main.git_activity(&root), Some(GitActivity::Fetch));
    assert!(!main.switching_worktree(&subfolder));
    assert!(main.begin_git_operation(&root, GitActivity::Push).is_err());
    drop(fetch);
    assert_eq!(main.git_activity(&root), None);
    assert!(peer.begin_worktree_switch(&root).is_err());
    main.stop(first).unwrap();
    drain(&mut main, first, &events);

    let switch = peer.begin_worktree_switch(&root).unwrap();
    assert!(main.submit("during checkout").is_err());
    assert!(main.begin_worktree_switch(&root).is_err());
    assert!(main.set_working_directory(session, &independent.0).is_err());
    assert!(
        peer.set_working_directory(other_session, &subfolder)
            .is_err()
    );
    assert_eq!(peer.snapshot.active_project, Some(other_project));
    let independent_switch = main.begin_worktree_switch(&independent.0).unwrap();
    drop(independent_switch);
    let (other, other_events) = peer.submit("independent").unwrap();
    drop(peer);
    assert_eq!(main.git_activity(&root), Some(GitActivity::Checkout));
    assert!(main.switching_worktree(&subfolder));
    main.stop(other).unwrap();
    drain(&mut main, other, &other_events);
    drop(switch);
    assert!(!main.switching_worktree(&subfolder));
    let (resumed, resumed_events) = main.submit("after checkout").unwrap();
    main.stop(resumed).unwrap();
    drain(&mut main, resumed, &resumed_events);
}

#[test]
fn first_send_creates_the_selected_worktree_and_later_turns_reuse_it() -> anyhow::Result<()> {
    use fastvibe_core::worktree::draft::{Choice, bases};
    use std::{fs, path::Path, process::Command};
    let (dir, mut app, requests) = empty_workspace(Mode::Complete);
    let root = dir.0.join("project");
    fs::create_dir(&root)?;
    let root = root.canonicalize()?;
    let git = |cwd: &Path, args: &[&str]| -> anyhow::Result<String> {
        let out = Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=dev@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?.trim().into())
    };
    git(&root, &["init", "-b", "main"])?;
    fs::write(root.join("tracked"), "selected base")?;
    git(&root, &["add", "tracked"])?;
    git(&root, &["commit", "-m", "base"])?;
    let base = git(&root, &["rev-parse", "HEAD"])?;
    git(&root, &["update-ref", "refs/remotes/origin/release", &base])?;
    git(&root, &["branch", "fastvibe/feature"])?;
    fs::write(root.join("tracked"), "later commit")?;
    git(&root, &["commit", "-am", "next"])?;
    fs::write(root.join("tracked"), "uncommitted")?;
    fs::write(root.join("original-only"), "untracked")?;
    let project = app.add_project(root.clone())?;
    let id = app.new_session()?;
    app.save_draft(id, "go".into())?;
    let reference = "refs/remotes/origin/release";
    assert!(
        bases(&root)?
            .iter()
            .any(|b| b.remote && b.reference == reference)
    );
    app.repo.set_checkout_choice(
        project,
        Choice {
            enabled: true,
            base: Some(reference.into()),
        },
    )?;
    app.repo.set_checkout_slug(id, "feature".into())?;
    app.refresh()?;
    assert_eq!(
        git(&root, &["worktree", "list", "--porcelain"])?
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
    let stale = app.prepare_checkout_job(id, "go".into())?;
    app.repo.set_worktree_settings(
        project,
        fastvibe_core::worktree::settings::Settings {
            setup: Some("exit 5".into()),
            ..Default::default()
        },
    )?;
    assert!(app.finish_checkout_job(id, stale()).is_err());
    app.refresh()?;
    let failed = app.prepare_checkout_job(id, "go".into())?;
    assert!(app.finish_checkout_job(id, failed()).is_err());
    assert!(requests.lock().unwrap().is_empty());
    assert_eq!(app.repo.session(id)?.draft, "go");
    let job = app.prepare_checkout_after(
        id,
        "go".into(),
        Some(fastvibe_core::repository::SetupAction::Skip),
    )?;
    assert!(app.prepare_checkout_job(id, "go".into()).is_err());
    let peer_id = app.new_session()?;
    let (run, events) = app.finish_checkout_job(id, job())?;
    drain(&mut app, run, &events);
    assert_eq!(app.active().unwrap().id, peer_id);
    let s = app.repo.session(id)?;
    let tree = s.checkout.unwrap();
    assert_eq!(tree.oid, base);
    assert_eq!(tree.branch, "fastvibe/feature-2");
    assert_eq!(git(&tree.path, &["branch", "--show-current"])?, tree.branch);
    assert_eq!(s.working_directory, tree.path);
    assert_eq!(
        fs::read_to_string(tree.path.join("tracked"))?,
        "selected base"
    );
    assert!(!tree.path.join("original-only").exists());
    assert_eq!(git(&root, &["branch", "--show-current"])?, "main");
    assert_eq!(fs::read_to_string(root.join("tracked"))?, "uncommitted");
    assert!(root.join("original-only").is_file());
    assert_eq!(app.repo.run_directory(run)?, Some(tree.path.clone()));
    assert_eq!(requests.lock().unwrap()[0].working_directory, tree.path);
    app.select_session(id)?;
    let (next, rx) = app.submit("continue")?;
    drain(&mut app, next, &rx);
    assert_eq!(requests.lock().unwrap()[1].working_directory, tree.path);
    git(&root, &["worktree", "remove", tree.path.to_str().unwrap()])?;
    let (restored, rx) = app.submit("restore")?;
    drain(&mut app, restored, &rx);
    assert_eq!(git(&tree.path, &["rev-parse", "HEAD"])?, base);
    assert_eq!(requests.lock().unwrap()[2].working_directory, tree.path);
    let persisted = Repository::open(dir.0.join("state.db"))?;
    assert_eq!(persisted.session(id)?.checkout, Some(tree));
    assert!(
        persisted
            .snapshot()?
            .projects
            .iter()
            .any(|p| p.id == project && p.checkout.enabled)
    );
    app.repo
        .set_worktree_settings(project, Default::default())?;
    app.repo.set_checkout_choice(
        project,
        Choice {
            enabled: true,
            base: None,
        },
    )?;
    let following = app.new_session()?;
    app.save_draft(following, "follow the project head".into())?;
    let send = app.prepare_checkout_job(following, "follow the project head".into())?;
    git(&root, &["switch", "-c", "latest-work"])?;
    git(&root, &["commit", "--allow-empty", "-m", "moved HEAD"])?;
    let latest = git(&root, &["rev-parse", "HEAD"])?;
    let (follow_run, events) = app.finish_checkout_job(following, send())?;
    drain(&mut app, follow_run, &events);
    let followed = app.repo.session(following)?.checkout.unwrap();
    assert_eq!(followed.base, "latest-work");
    assert_eq!(followed.oid, latest);
    assert_eq!(
        app.repo.run_directory(follow_run)?,
        Some(followed.path.clone())
    );
    assert_eq!(requests.lock().unwrap()[3].working_directory, followed.path);
    Ok(())
}

#[test]
fn worktree_observations_follow_another_panes_checkout_and_directory_change() {
    let (dir, mut main, _) = setup(Mode::Complete);
    let root = dir.0.canonicalize().unwrap();
    let src = root.join("src");
    std::fs::create_dir(&src).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
        vec!["branch", "other"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let mut peer = main.for_pane(Uuid::new_v4()).unwrap();
    let session = peer.active().unwrap().id;
    peer.set_working_directory(session, &src).unwrap();
    main.refresh().unwrap();
    assert_eq!(main.active().unwrap().working_directory, src);
    let read_branch = |app: &Controller| {
        fastvibe_core::worktree::inspect(&app.active().unwrap().working_directory)
            .unwrap()
            .unwrap()
            .branch
            .unwrap()
    };
    assert_eq!(read_branch(&main), "main");
    let checkout = |branch: &str| {
        let _lease = peer.begin_worktree_switch(&root)?;
        fastvibe_core::worktree::switch_branch(&root, branch)
    };
    assert!(checkout("missing").is_err());
    checkout("other").unwrap();
    assert_eq!(read_branch(&peer), "other");
    assert_eq!(read_branch(&main), "other");
    assert!(!main.switching_worktree(&src));
}

#[test]
fn native_edits_have_one_review_after_the_answer_in_live_and_reopened_history() {
    use fastvibe_app::presentation::{
        DisplayRow, event_label, project_display_rows, reviewed_files,
    };
    use serde_json::json;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let workspace = Workspace::new();
        let path = workspace.0.join("db");
        let repo = Repository::open(&path).unwrap();
        let project = repo.add_project(workspace.0.clone()).unwrap();
        let session = repo.create_session(project).unwrap();
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)
            .unwrap();
        let run = repo.prepare(session, "update main").unwrap().run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default()).unwrap();
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        let patch = "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let frames = if harness == HarnessId::Codex {
            vec![
                json!({"method":"item/completed","params":{"threadId":"s","item":{"id":"edit","type":"fileChange","status":"completed","changes":[{"path":"src/main.rs","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new\n"}]}}}),
                json!({"method":"turn/diff/updated","params":{"threadId":"s","turnId":"t","diff":patch}}),
                json!({"method":"item/completed","params":{"threadId":"s","item":{"type":"agentMessage","id":"a","text":"done"}}}),
                json!({"method":"future/event","params":{"threadId":"s","data":"extension"}}),
            ]
        } else {
            vec![
                json!({"type":"assistant","session_id":"s","message":{"id":"edit","content":[{"type":"tool_use","id":"tool","name":"Edit","input":{"file_path":"src/main.rs","old_string":"old","new_string":"new"}}]}}),
                json!({"type":"user","session_id":"s","message":{"content":[{"type":"tool_result","tool_use_id":"tool","content":"edited"}]}}),
                json!({"type":"assistant","session_id":"s","message":{"id":"a","content":[{"type":"text","text":"done"}]}}),
                json!({"type":"future_event","session_id":"s","data":"extension"}),
            ]
        };
        for frame in frames {
            let events = if harness == HarnessId::Codex {
                codex.parse(&frame)
            } else {
                claude.parse(&frame)
            };
            app.receive_batch(run, &events).unwrap();
            let rows = project_display_rows(&app.timeline, app.view.as_ref());
            assert!(
                !rows
                    .iter()
                    .any(|row| matches!(row, DisplayRow::FileChanges { .. }))
            );
        }
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        let check = |app: &Controller| {
            let rows = project_display_rows(&app.timeline, app.view.as_ref());
            assert!(
                matches!(
                    rows.as_slice(),
                    [
                        DisplayRow::Message { .. },
                        DisplayRow::StepGroup { .. },
                        DisplayRow::Message { .. },
                        DisplayRow::FileChanges { .. }
                    ]
                ),
                "{harness:?}: {rows:?}"
            );
            let files = reviewed_files(&app.view.as_ref().unwrap().runs[0].view);
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].path, "src/main.rs");
            assert_eq!(files[0].changes.len(), 1);
            let change = &files[0].changes[0];
            assert!(
                change.diff.as_ref().is_some_and(|p| p.contains("+new"))
                    || change.after.as_deref() == Some("new")
            );
        };
        check(&app);
        assert!(
            app.repo
                .recorded_events(session, 0, i64::MAX, 100)
                .unwrap()
                .iter()
                .any(|r| event_label(&r.event) == "扩展事件")
        );
        drop(app);
        check(
            &Controller::new(Repository::open(&path).unwrap(), HarnessRegistry::default()).unwrap(),
        );
    }
}

#[test]
fn moving_closing_and_restoring_panes_preserves_the_running_session() {
    use fastvibe_app::pane_layout::{DragTarget, PaneLayout, SplitSide};
    let (workspace, mut host, _) = setup(Mode::Wait);
    let slot = Uuid::new_v4();
    let original = host.active().unwrap().id;
    let mut layout = PaneLayout::default();
    layout
        .split(Uuid::nil(), slot, SplitSide::Right, 1600., 800.)
        .unwrap();
    let mut peer = host.for_pane(slot).unwrap();
    let alternate = peer.new_session().unwrap();
    let (run, events) = peer.submit("keep running").unwrap();
    layout
        .move_pane(slot, DragTarget::Center(Uuid::nil()), 1600., 800.)
        .unwrap();
    assert!(layout.close(Uuid::nil()));
    host.repo
        .set_preference_value("pane_layout", &layout)
        .unwrap();
    drop(peer);
    assert_eq!(host.running_session(run), Some(alternate));
    host.stop(run).unwrap();
    drain(&mut host, run, &events);
    assert_eq!(host.active().unwrap().id, original);
    drop(host);
    let reopened = Controller::new(
        Repository::open(workspace.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    let saved: PaneLayout = reopened
        .repo
        .preference_value("pane_layout")
        .unwrap()
        .unwrap();
    assert_eq!(saved.slots(), [slot]);
    let pane = reopened.for_pane(saved.focused()).unwrap();
    assert_eq!(pane.active().unwrap().id, alternate);
    assert_eq!(
        pane.view.as_ref().unwrap().runs[0].view.state,
        Some(RunState::Stopped)
    );
}

#[test]
fn scheduled_submissions_leave_draft_attachments_for_the_manual_send() {
    use fastvibe_core::attachment::ImportedAttachment;
    let (_dir, mut app, requests) = setup(Mode::Complete);
    let session = app.active().unwrap().id;
    let attachment = ImportedAttachment::text("notes.txt", "my notes".into()).unwrap();
    let id = attachment.attachment.id;
    app.save_draft(session, "unsent".into()).unwrap();
    app.repo
        .add_draft_attachments(session, std::slice::from_ref(&attachment))
        .unwrap();
    let (scheduled, rx) = app.submit_for(session, "routine prompt").unwrap();
    assert_eq!(app.active().unwrap().draft, "unsent");
    assert_eq!(app.active().unwrap().draft_attachments[0].id, id);
    drain(&mut app, scheduled, &rx);
    app.save_draft(session, String::new()).unwrap();
    let (manual, rx) = app.submit("").unwrap();
    drain(&mut app, manual, &rx);
    let received = requests.lock().unwrap();
    assert!(received[0].attachments.is_empty());
    assert_eq!(received[1].attachments, vec![attachment]);
    assert!(app.active().unwrap().draft_attachments.is_empty());
    assert!(app.repo.sent_attachments(scheduled).unwrap().is_empty());
    assert_eq!(app.repo.sent_attachments(manual).unwrap()[0].id, id);
    let view = &app.view.as_ref().unwrap().runs[1].view;
    assert!(matches!(
        view.messages[0].value.blocks.as_slice(),
        [ContentBlock::File(_)]
    ));
}

#[test]
fn steering_waits_for_ack_and_keeps_unconfirmed_items_paused_even_after_success() {
    for mode in [Mode::Steer, Mode::Unacknowledged] {
        let (_ws, mut app, _) = setup(mode);
        let session = app.active().unwrap().id;
        let (run, rx) = app.submit("start").unwrap();
        let item = app.repo.queue_draft(session, "follow-up").unwrap();
        assert!(app.can_steer());
        app.send_queued_now(run, item).unwrap();
        assert!(app.steer_pending(item));
        assert!(app.send_queued_now(run, item).is_err());
        drain(&mut app, run, &rx);
        let saved = app.repo.session(session).unwrap();
        let users = app
            .repo
            .messages(session)
            .unwrap()
            .into_iter()
            .filter(|m| m.role == Role::User)
            .count();
        if matches!(mode, Mode::Steer) {
            assert!(saved.queue.is_empty());
            assert_eq!(users, 2);
        } else {
            assert_eq!(saved.queue[0].id, item);
            assert!(saved.queue_paused);
            assert_eq!(users, 1);
        }
        assert_eq!(app.next_queued(session).unwrap(), None);
    }
}

#[test]
fn selecting_a_queued_item_on_a_nonsteering_driver_stops_the_right_turn_and_runs_it_next() {
    let (_ws, mut app, _) = setup(Mode::Wait);
    let session = app.active().unwrap().id;
    let (run, rx) = app.submit("start").unwrap();
    let first = app.repo.queue_draft(session, "first").unwrap();
    let selected = app.repo.queue_draft(session, "chosen").unwrap();
    assert!(!app.can_steer());
    app.send_queued_now(run, selected).unwrap();
    drain(&mut app, run, &rx);
    assert_eq!(app.next_queued(session).unwrap(), Some(selected));
    let other = app.new_session().unwrap();
    let (next, nrx) = app.start_queued(session, selected).unwrap();
    assert_eq!(app.active().unwrap().id, other);
    assert_eq!(app.running_session(next), Some(session));
    assert_eq!(app.repo.session(session).unwrap().queue[0].id, first);
    app.stop(next).unwrap();
    drain(&mut app, next, &nrx);
    assert_eq!(app.next_queued(session).unwrap(), None);
    assert!(app.repo.session(session).unwrap().queue_paused);
}

#[test]
fn side_answer_outlives_its_pane_and_stops_independently_of_main_work() {
    let (dir, mut app, requests) = setup(Mode::Wait);
    let root = dir.0.canonicalize().unwrap();
    let session = app.active().unwrap().id;
    let (main, main_events) = app.submit("original user turn").unwrap();
    let peer = app.for_pane(Uuid::new_v4()).unwrap();
    let (id, events) = peer.ask_side(session, "Why?", "passage").unwrap();
    drop(peer);
    loop {
        let event = receive(&events);
        let got_text = matches!(event, AgentEvent::MessageUpsert { .. });
        app.receive_side(id, &[event]).unwrap();
        if got_text {
            break;
        }
    }
    assert!(app.ask_side(session, "duplicate", "").is_err());
    assert!(app.worktree_in_use(&root));
    assert_eq!(
        app.repo.side_history(session).unwrap().entries[0].answer,
        "side only"
    );
    app.clear_side(session).unwrap();
    assert!(app.repo.side_history(session).unwrap().entries.is_empty());
    let outcome = receive(&events);
    assert!(matches!(
        outcome,
        AgentEvent::Finished {
            state: RunState::Stopped,
            ..
        }
    ));
    app.receive_side(id, &[outcome]).unwrap();
    assert_eq!(app.active_run().unwrap().0, main);
    assert_eq!(requests.lock().unwrap().len(), 1);
    app.stop(main).unwrap();
    drain(&mut app, main, &main_events);
    assert!(!app.worktree_in_use(&root));
    assert!(
        app.repo
            .messages(session)
            .unwrap()
            .iter()
            .all(|m| !m.content.contains("side only"))
    );
}

#[test]
fn text_size_updates_open_and_new_panes_and_reopens_with_the_chat() -> anyhow::Result<()> {
    use fastvibe_app::presentation::TextSize;
    let (dir, mut main, _) = setup(Mode::Complete);
    let chat = main.active().unwrap().id;
    let (run, events) = main.submit("hello")?;
    drain(&mut main, run, &events);
    main.save_draft(chat, "unsent".into())?;
    let history = main.repo.messages(chat)?;

    assert_eq!(main.text_size(), TextSize::Default);
    let peer = main.for_pane(Uuid::new_v4())?;
    for (size, input, body) in [(TextSize::Small, 12., 11.), (TextSize::Large, 14., 13.)] {
        peer.set_text_size(size)?;
        assert_eq!(main.text_size(), size);
        assert_eq!(main.text_size().composer(), input);
        assert_eq!(peer.text_size().prose(), body);
    }
    assert_eq!(main.for_pane(Uuid::new_v4())?.text_size(), TextSize::Large);
    drop((main, peer));

    let restored = Controller::new(
        Repository::open(dir.0.join("state.db"))?,
        HarnessRegistry::default(),
    )?;
    assert_eq!(restored.text_size(), TextSize::Large);
    assert_eq!(restored.repo.session(chat)?.draft, "unsent");
    assert_eq!(restored.repo.messages(chat)?, history);
    Ok(())
}

#[test]
fn send_preference_is_shared_by_split_panes_and_survives_restart() {
    use fastvibe_app::composer_keys::SendKey;
    let (dir, mut main, _) = setup(Mode::Complete);
    let chat = main.active().unwrap().id;
    main.save_draft(chat, "a draft with\na newline".into())
        .unwrap();
    assert_eq!(main.send_key(), SendKey::Enter);
    let pane = main.for_pane(Uuid::new_v4()).unwrap();
    pane.set_send_key(SendKey::ModEnter).unwrap();
    assert_eq!(main.send_key(), SendKey::ModEnter);
    assert_eq!(pane.send_key(), main.send_key());
    drop((pane, main));
    let restored = Controller::new(
        Repository::open(dir.0.join("state.db")).unwrap(),
        HarnessRegistry::default(),
    )
    .unwrap();
    assert_eq!(restored.send_key(), SendKey::ModEnter);
    assert_eq!(
        restored.repo.session(chat).unwrap().draft,
        "a draft with\na newline"
    );
}

#[cfg(unix)]
#[test]
fn both_native_transports_reopen_the_same_answered_question() -> anyhow::Result<()> {
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        check_reopened_questions(harness, "normal")?;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn partial_and_skipped_questions_settle_and_replay_on_both_transports() -> anyhow::Result<()> {
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        for scenario in ["partial answers", "skip all"] {
            check_reopened_questions(harness, scenario)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn check_reopened_questions(harness: HarnessId, scenario: &str) -> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        DisplayRow, first_waiting_row, project_display_rows, waiting_label,
    };
    use std::os::unix::fs::PermissionsExt;

    let dir = Workspace::new();
    let program = dir.0.join("fixture-cli");
    std::fs::write(
        &program,
        include_str!("../../fastvibe-core/tests/fixtures/fake_harness.py"),
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
    let executable = program.to_string_lossy().into_owned();
    let mut registry = HarnessRegistry::default();
    registry.register(match harness {
        HarnessId::Codex => Arc::new(CodexHarness { executable }),
        HarnessId::ClaudeCode => Arc::new(ClaudeCodeHarness { executable }),
        _ => unreachable!(),
    })?;
    let database = dir.0.join("state.db");
    let mut app = Controller::new(Repository::open(&database)?, registry)?;
    app.add_project(dir.0.clone())?;
    app.new_session()?;
    let (run, rx) = app.submit(scenario)?;
    let mut replied = false;
    loop {
        let event = receive(&rx);
        app.receive(run, &event)?;
        if matches!(event, AgentEvent::RequestOpened(_)) {
            let view = app.view.as_ref().unwrap();
            let rows = project_display_rows(&app.timeline, Some(view));
            assert_eq!(view.runs[0].harness, harness);
            assert_eq!(view.runs[0].view.state, Some(RunState::Waiting));
            assert!(
                matches!(&rows[..], [.., DisplayRow::Interaction { .. }, DisplayRow::LiveTurn { run_id }] if *run_id == run)
            );
            let (_, _, card) = first_waiting_row(&rows, view).unwrap();
            assert_eq!(waiting_label(Some(card)), "等待你的回答");
            let InteractionBody::Questions(q) = &card.body else {
                panic!("expected question")
            };
            assert!(q.iter().all(|q| q.skippable && q.allow_text));
            let answers = if scenario == "skip all" {
                BTreeMap::new()
            } else {
                BTreeMap::from([(q[0].id.clone(), vec!["yes".into()])])
            };
            let id = card.id.clone();
            app.respond(run, &id, InteractionResponse::Answers(answers))?;
            replied = true;
        }
        if let AgentEvent::Finished { state, error } = event {
            assert_eq!(state, RunState::Completed, "{error:?}");
            break;
        }
    }
    assert!(replied);
    let live = app.view.clone();
    drop(app);
    let reopened = Controller::new(Repository::open(&database)?, HarnessRegistry::default())?;
    assert_eq!(reopened.view, live);
    let view = reopened.view.as_ref().unwrap();
    let rows = project_display_rows(&reopened.timeline, Some(view));
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, DisplayRow::LiveTurn { .. }))
    );
    assert!(first_waiting_row(&rows, view).is_none());
    let card = &view.runs[0].view.interactions[0].value;
    assert_eq!(card.state, InteractionState::Resolved);
    let (InteractionBody::Questions(q), Some(InteractionReply::Answers(answer))) =
        (&card.body, &card.reply)
    else {
        panic!("answered question lost on replay")
    };
    assert_eq!(q[0].text, "Which?");
    let expected = if scenario == "skip all" {
        BTreeMap::new()
    } else {
        BTreeMap::from([(q[0].id.clone(), AnswerRecord::Visible(vec!["yes".into()]))])
    };
    assert_eq!(answer, &expected);
    if scenario != "normal" {
        assert_eq!(q.len(), 2);
        assert!(q[1].secret);
    }
    Ok(())
}

#[test]
fn both_native_shells_project_the_same_command_card_live_and_from_disk() {
    use fastvibe_app::presentation::{
        DisplayRow, StepItem, effective_tool_kind, project_display_rows,
        tool_output::{ShellResult, Tone, command},
        tool_summary,
    };
    use serde_json::json;

    let check = |app: &Controller, finished: bool| {
        let snapshot = app.view.as_ref().unwrap();
        let rows = project_display_rows(&app.timeline, Some(snapshot));
        let mut work = rows.iter().filter_map(|row| match row {
            DisplayRow::StepGroup { items, .. } => Some(items),
            _ => None,
        });
        let [StepItem::Tool { index, .. }] = work.next().unwrap().as_slice() else {
            panic!("expected one shell card: {rows:?}")
        };
        assert!(work.next().is_none());
        let tool = &snapshot.runs[0].view.tools[*index].value;
        assert_eq!(effective_tool_kind(tool), ToolKind::Command);
        assert_eq!(command(tool), Some("cargo test"));
        assert_eq!(tool_summary(tool), "执行命令 · cargo test");
        assert_eq!(
            fastvibe_app::presentation::tool_heading(tool, None),
            ("运行".into(), Some("cargo test".into()))
        );
        assert_eq!(tool.display_status() == ToolStatus::Failed, finished);
        let result = ShellResult::from_tool(tool);
        assert_eq!(result.failed, finished);
        if finished {
            assert_eq!(result.exit, Some(3));
            assert_eq!(tool.duration_ms, Some(250));
            assert_eq!(
                &result.printed.text[result.body.clone()],
                "starting\nfailed"
            );
            assert_eq!(
                result.printed.styles,
                [(result.body.end - 6..result.body.end, Tone::Red)]
            );
        }
    };
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("history.db");
        let repo = Repository::open(&db).unwrap();
        let project = repo.add_project(dir.0.clone()).unwrap();
        let session = repo.create_session(project).unwrap();
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)
            .unwrap();
        let run = repo.prepare(session, "run tests").unwrap().run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default()).unwrap();
        let out = "starting\n\x1b[31mfailed\x1b[0m\n";
        let frames = if harness == HarnessId::Codex {
            vec![
                json!({"method":"item/started","params":{"threadId":"s","item":{"type":"commandExecution","id":"cmd","command":"cargo test","status":"inProgress"}}}),
                json!({"method":"item/commandExecution/outputDelta","params":{"threadId":"s","itemId":"cmd","delta":"starting\n"}}),
                json!({"method":"item/completed","params":{"threadId":"s","item":{"type":"commandExecution","id":"cmd","command":"cargo test","status":"failed","exitCode":3,"durationMs":250,"aggregatedOutput":out}}}),
            ]
        } else {
            vec![
                json!({"type":"assistant","session_id":"s","message":{"id":"a","content":[{"type":"tool_use","id":"cmd","name":"Bash","input":{"command":"cargo test"}}]}}),
                json!({"type":"user","session_id":"s","message":{"content":[{"type":"tool_result","tool_use_id":"cmd","content":[{"type":"text","text":format!("Error: Exit code 3\n{out}")}],"is_error":true}]},"tool_use_result":{"durationMs":250}}),
            ]
        };
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        for (index, frame) in frames.iter().enumerate() {
            let events = if harness == HarnessId::Codex {
                codex.parse(frame)
            } else {
                claude.parse(frame)
            };
            for event in events {
                app.receive(run, &event).unwrap();
            }
            check(&app, index + 1 == frames.len());
            if index == 1 && harness == HarnessId::Codex {
                let t = &app.view.as_ref().unwrap().runs[0].view.tools[0].value;
                assert_eq!(t.input.as_ref().unwrap()["command"], "cargo test");
                let result = ShellResult::from_tool(t);
                assert_eq!(&result.printed.text[result.body], "starting");
            }
        }
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        drop(app);
        check(
            &Controller::new(Repository::open(&db).unwrap(), HarnessRegistry::default()).unwrap(),
            true,
        );
    }
}

#[test]
fn streaming_updates_replace_only_changed_turns_and_match_a_full_history_replay()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, project_display_rows};
    use fastvibe_core::repository::ViewCursor;
    let dir = Workspace::new();
    let mut app = Controller::new(Repository::memory()?, HarnessRegistry::default())?;
    let project = app.repo.add_project(dir.0.clone())?;
    let session = app.repo.create_session(project)?;
    app.reload_selection()?;
    let settled = AgentEvent::Finished {
        state: RunState::Completed,
        error: None,
    };
    let update = |app: &Controller, cursor: &mut Option<ViewCursor>, rows: &mut Vec<DisplayRow>| {
        let (keep, suffix) = app.transcript_update(*cursor, rows);
        rows.truncate(keep);
        rows.extend(suffix);
        assert_eq!(
            *rows,
            project_display_rows(&app.timeline, app.view.as_ref())
        );
        *cursor = app.view.as_ref().map(|v| v.cursor);
        keep
    };
    let mut rows = vec![];
    let mut cursor = None;
    for _ in 0..8 {
        let before = rows.len();
        let run = app.repo.prepare(session, "hello")?.run_id;
        app.receive(
            run,
            &AgentEvent::text("same", ContentKind::Text, "Hi", false),
        )?;
        assert_eq!(update(&app, &mut cursor, &mut rows), before);
        app.receive(run, &AgentEvent::text("same", ContentKind::Text, "!", true))?;
        assert_eq!(update(&app, &mut cursor, &mut rows), before);
        app.receive(run, &settled)?;
        assert_eq!(update(&app, &mut cursor, &mut rows), before);
        assert_eq!(update(&app, &mut cursor, &mut rows), rows.len());
    }
    let before = rows.len();
    let first = app.repo.prepare(session, "one")?.run_id;
    app.receive(first, &settled)?;
    let second = app.repo.prepare(session, "two")?.run_id;
    app.receive(second, &settled)?;
    // A hidden pane can cross more than one turn between two paints.
    assert_eq!(update(&app, &mut cursor, &mut rows), before);
    app.reload_selection()?;
    assert_eq!(update(&app, &mut cursor, &mut rows), rows.len());
    let unrelated = app.repo.create_session(project)?;
    app.reload_selection()?;
    assert_eq!(update(&app, &mut cursor, &mut rows), 0);
    assert_eq!(cursor.unwrap().session_id, unrelated);
    assert!(rows.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn nonblocking_question_uses_the_original_card_during_steer_resume_and_replay() -> anyhow::Result<()>
{
    use fastvibe_app::presentation::{DisplayRow, first_waiting_row, project_display_rows};
    use std::os::unix::fs::PermissionsExt;
    for scenario in ["async live", "async next", "async later", "async skip"] {
        let dir = Workspace::new();
        let cli = dir.0.join("fake-codex");
        std::fs::write(
            &cli,
            include_str!("../../fastvibe-core/tests/fixtures/fake_harness.py"),
        )?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700))?;
        let open = || -> anyhow::Result<Controller> {
            let mut registry = HarnessRegistry::default();
            registry.register(Arc::new(CodexHarness {
                executable: cli.to_string_lossy().into_owned(),
            }))?;
            Controller::new(Repository::open(dir.0.join("state.db"))?, registry)
        };
        let mut app = open()?;
        app.add_project(dir.0.clone())?;
        let chat = app.new_session()?;
        let (origin, events) = app.submit(scenario)?;
        app.repo.draft(chat, "still writing".into())?;
        let answers = BTreeMap::from([("1".to_owned(), vec!["Tests".to_owned()])]);
        let mut ask = None;
        loop {
            let event = receive(&events);
            app.receive(origin, &event)?;
            if ask.is_none()
                && let AgentEvent::Normalized(e) = &event
                && let Change::Interaction(q) = &e.change
            {
                let view = app.view.as_ref().unwrap();
                let rows = project_display_rows(&app.timeline, Some(view));
                assert!(first_waiting_row(&rows, view).is_none());
                assert_eq!(view.runs[0].view.state, Some(RunState::Running));
                assert_eq!(
                    rows.iter()
                        .filter(|r| matches!(r, DisplayRow::Interaction { .. }))
                        .count(),
                    1
                );
                ask = Some(q.id.clone());
                if matches!(scenario, "async live" | "async next") {
                    assert!(
                        app.answer_followup(origin, &q.id, answers.clone())?
                            .is_none()
                    );
                    assert!(app.answer_followup(origin, &q.id, answers.clone()).is_err());
                }
            }
            if let AgentEvent::Finished { state, error } = event {
                assert_eq!(state, RunState::Completed, "{scenario}: {error:?}");
                break;
            }
        }
        let id = ask.expect("async card");
        drop(app);
        let mut app = open()?;
        let started = match scenario {
            "async later" => app.answer_followup(origin, &id, answers.clone())?,
            "async skip" => app.answer_followup(origin, &id, BTreeMap::new())?,
            "async next" => {
                let queued = app.active().unwrap().queue[0].id;
                Some(app.start_queued(chat, queued)?)
            }
            _ => None,
        };
        assert_eq!(
            started.is_some(),
            matches!(scenario, "async next" | "async later")
        );
        if let Some((run, events)) = started {
            loop {
                let event = receive(&events);
                app.receive(run, &event)?;
                if let AgentEvent::Finished { state, error } = event {
                    assert_eq!(state, RunState::Completed, "{scenario}: {error:?}");
                    break;
                }
            }
        }
        assert!(app.answer_followup(origin, &id, answers.clone()).is_err());
        drop(app);
        let app = open()?;
        let view = app.view.as_ref().unwrap();
        let card = &view.runs[0].view.interactions[0].value;
        assert_eq!(card.state, InteractionState::Resolved);
        let Some(InteractionReply::Answers(records)) = &card.reply else {
            panic!("lost receipt")
        };
        assert_eq!(records.len(), usize::from(scenario != "async skip"));
        if scenario != "async skip" {
            assert_eq!(records["1"], AnswerRecord::Visible(vec!["Tests".into()]));
        }
        assert_eq!(app.active().unwrap().draft, "still writing");
        assert!(app.active().unwrap().queue.is_empty());
        let rows = project_display_rows(&app.timeline, Some(view));
        assert_eq!(
            rows.iter()
                .filter(|r| matches!(r, DisplayRow::Interaction { .. }))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter(|r| matches!(r, DisplayRow::Message { .. }))
                .count(),
            1,
            "only the initial user prompt"
        );
    }
    Ok(())
}

#[test]
fn one_approval_row_keeps_the_decision_proposed_edit_and_actual_result() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, PermissionCard, StepItem, project_display_rows};
    use serde_json::json;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dir.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "edit")?.run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        let path = dir.0.join("src/lib.rs");
        let input = json!({"file_path":path,"old_string":"old\n","new_string":"new\n"});
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        let change = |text| json!([{"kind":{"type":"update"},"path":path,"diff":text}]);
        let item = |method: &str, status: &str, changes| {
            json!({"method":method,"params":{
                "threadId":"root","turnId":"turn","item":{"type":"fileChange","id":"write","status":status,"changes":changes}
            }})
        };
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        let start = if harness == HarnessId::Codex {
            codex.parse(&item(
                "item/started",
                "inProgress",
                change("-earlier\n+change\n"),
            ))
        } else {
            claude.parse(
                &json!({"type":"assistant","session_id":"root","message":{"id":"turn","content":[
                    {"type":"tool_use","id":"write","name":"Edit","input":input}
                ]}}),
            )
        };
        app.receive_batch(run, &start)?;
        let (method, params) = if harness == HarnessId::Codex {
            (
                "item/fileChange/requestApproval",
                json!({"threadId":"root","turnId":"turn","itemId":"write","reason":"Update the public name"}),
            )
        } else {
            (
                "can_use_tool",
                json!({"tool_use_id":"write","tool_name":"Edit","input":input,"description":"Update the public name"}),
            )
        };
        app.receive(
            run,
            &AgentEvent::RequestOpened(HarnessRequest {
                harness,
                method: method.into(),
                params,
                request_id: "review".into(),
                wire_id: json!("review"),
                kind: RequestKind::Permission,
            }),
        )?;
        if harness == HarnessId::Codex {
            let patch = |thread, diff| {
                json!({"method":"item/fileChange/patchUpdated","params":{
                    "threadId":thread,"turnId":"turn","itemId":"write","changes":change(diff)
                }})
            };
            app.receive_batch(run, &codex.parse(&patch("root", "-old\n+new\n")))?;
            app.receive_batch(run, &codex.parse(&patch("another-thread", "+unrelated\n")))?;
        }
        let mut foreign = ToolView::new("write".into());
        foreign.kind = ToolKind::Command;
        foreign.name = "Bash".into();
        foreign.status = ToolStatus::Completed;
        foreign.stdout = Some("unrelated output".into());
        app.receive(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent {
                scope: Scope {
                    session_id: Some("another-thread".into()),
                    item_id: Some("write".into()),
                    ..Default::default()
                },
                change: Change::Tool(Box::new(foreign)),
            })),
        )?;
        let check = |app: &Controller, acknowledged: bool, done: bool| {
            let session = app.view.as_ref().unwrap();
            let view = &session.runs[0].view;
            let request = &view.interactions[0].value;
            let card = PermissionCard::new(request, Some(&dir.0)).unwrap();
            assert_eq!(card.summary(), "修改文件 · src/lib.rs");
            assert_eq!(card.reason, Some("Update the public name"));
            assert_eq!(card.paths.len(), 1);
            assert_eq!(card.paths[0].counts, Some((1, 1)));
            if harness == HarnessId::Codex {
                assert_eq!(card.files[0].diff.as_deref(), Some("-old\n+new\n"));
            }
            let rows = project_display_rows(&app.timeline, Some(session));
            let receipt = rows
                .iter()
                .filter_map(|r| match r {
                    DisplayRow::Interaction { index: 0, tool, .. } => Some(*tool),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(receipt, [acknowledged.then_some(0)]);
            let independent: Vec<_> = rows
                .iter()
                .flat_map(|r| match r {
                    DisplayRow::StepGroup { items, .. } => items.as_slice(),
                    _ => &[],
                })
                .filter_map(|step| match step {
                    StepItem::Tool { index, .. } => Some(&view.tools[*index]),
                    _ => None,
                })
                .collect();
            assert!(
                independent
                    .iter()
                    .all(|tool| tool.scope.session_id.as_deref() == Some("another-thread"))
            );
            assert!(
                independent
                    .iter()
                    .any(|tool| tool.value.stdout.as_deref() == Some("unrelated output"))
            );
            if acknowledged {
                assert_eq!(
                    request.reply,
                    Some(InteractionReply::Choice("approve".into()))
                );
            }
            if done {
                let tool = &view.tools[receipt[0].unwrap()].value;
                assert_eq!(tool.display_status(), ToolStatus::Completed);
                if harness == HarnessId::Codex {
                    assert!(
                        tool.files
                            .iter()
                            .any(|f| f.diff.as_deref() == Some("+different\n+result\n"))
                    );
                } else {
                    assert!(tool.output.iter().any(
                        |block| matches!(block, ContentBlock::Text { text, .. } if text == "saved")
                    ));
                }
            }
        };
        check(&app, false, false);
        app.receive(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::InteractionReply {
                id: "review".into(),
                reply: InteractionReply::Choice("approve".into()),
            }))),
        )?;
        app.receive(
            run,
            &AgentEvent::RequestResolved {
                request_id: "review".into(),
            },
        )?;
        check(&app, true, false);
        let complete = if harness == HarnessId::Codex {
            codex.parse(&item(
                "item/completed",
                "completed",
                change("+different\n+result\n"),
            ))
        } else {
            claude.parse(
                &json!({"type":"user","session_id":"root","message":{"content":[
                    {"type":"tool_result","tool_use_id":"write","content":"saved"}
                ]}}),
            )
        };
        app.receive_batch(run, &complete)?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        check(&app, true, true);
        drop(app);
        check(
            &Controller::new(Repository::open(&db)?, HarnessRegistry::default())?,
            true,
            true,
        );
    }
    Ok(())
}

#[test]
fn pictures_from_codex_and_claude_share_tool_rows_and_reopen_with_the_original_run()
-> anyhow::Result<()> {
    use base64::Engine as _;
    use fastvibe_app::presentation::{
        DisplayRow, StepItem, pictures::ToolPictures, project_display_rows,
    };
    use fastvibe_core::attachment::{raster_preview, viewer_image};
    use serde_json::json;
    const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";

    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        let bytes = base64::engine::general_purpose::STANDARD.decode(GIF)?;
        std::fs::write(dir.0.join("snap.gif"), &bytes)?;
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dir.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "view the image")?.run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        if harness == HarnessId::Codex {
            let mut parser = CodexParser::default();
            for item in [
                json!({"type":"imageGeneration","id":"local","savedPath":"snap.gif","status":"completed"}),
                json!({"type":"mcpToolCall","id":"embedded","server":"pictures","tool":"preview","status":"completed","arguments":{"command":"thumbnail"},
                        "result":{"content":[{"type":"resource","resource":{"uri":"memory://capture","mimeType":"image/gif","blob":GIF}}]}}),
                json!({"type":"dynamicToolCall","id":"url","status":"completed",
                        "contentItems":[{"type":"inputImage","imageUrl":format!("data:image/gif;base64,{GIF}")}]}),
            ] {
                let events = parser.parse(&json!({"method":"item/completed","params":{"threadId":"root","turnId":"turn","item":item}}));
                app.receive_batch(run, &events)?;
            }
        } else {
            let mut parser = ClaudeParser::default();
            let call = json!({"type":"assistant","session_id":"root","message":{"id":"turn","content":[
                    {"type":"tool_use","id":"read","name":"Read","input":{"file_path":"snap.gif"}},
                    {"type":"tool_use","id":"embedded","name":"mcp__pictures__preview","input":{"command":"thumbnail"}}]}});
            app.receive_batch(run, &parser.parse(&call))?;
            let result = json!({"type":"user","session_id":"root","message":{"content":[
                    {"type":"tool_result","tool_use_id":"read","content":[{"type":"image","source":{"type":"base64","media_type":"image/gif","data":GIF}}]},
                    {"type":"tool_result","tool_use_id":"embedded","content":[{"type":"image","source":{"type":"base64","media_type":"image/gif","data":GIF}}]}]}});
            app.receive_batch(run, &parser.parse(&result))?;
        }
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let verify = |app: &Controller| -> anyhow::Result<()> {
            let session = app.view.as_ref().unwrap();
            let rows = project_display_rows(&app.timeline, Some(session));
            let tools = &session.runs[0].view.tools;
            let directory = app.repo.run_directory(run)?;
            assert_eq!(tools.len(), if harness == HarnessId::Codex { 3 } else { 2 });
            let mcp = tools
                .iter()
                .find(|t| t.value.kind == ToolKind::Mcp)
                .unwrap();
            assert_eq!(
                fastvibe_app::presentation::tool_summary(&mcp.value),
                "调用工具 · pictures/preview"
            );
            assert!(fastvibe_app::presentation::tool_output::command(&mcp.value).is_none());
            for (index, item) in tools.iter().enumerate() {
                assert!(rows.iter().any(|row| matches!(row, DisplayRow::StepGroup { items, .. } if
                    items.iter().any(|step| matches!(step, StepItem::Tool {index: ix, ..} if *ix==index)))), "{rows:?}");
                let pictures = ToolPictures::collect(&item.value);
                assert_eq!(pictures.pictures.len(), 1);
                assert!(!pictures.named);
                let file = pictures.pictures[0].source.bytes(directory.as_deref())?;
                assert_eq!(file, bytes);
                let (_, w, h) = raster_preview(&file, 96)?;
                assert_eq!((w, h), (1, 1));
                assert_eq!(viewer_image(file)?, ("image/gif".into(), bytes.clone()));
            }
            Ok(())
        };
        verify(&app)?;
        drop(app);
        verify(&Controller::new(
            Repository::open(&db)?,
            HarnessRegistry::default(),
        )?)?;
    }
    Ok(())
}

#[test]
fn markdown_picture_replies_keep_original_sources_after_streaming_relocation_and_reopen()
-> anyhow::Result<()> {
    use base64::Engine as _;
    use fastvibe_app::presentation::{
        DisplayRow, display_message_blocks, pictures::MarkdownPictures, project_display_rows,
        reply_markdown, reply_text,
    };
    use fastvibe_core::attachment::raster_preview;
    use serde_json::json;
    let text = "完成\n\n![图](./proof image.gif) ![同一张][proof]\n\n[打开原图][proof]\n\n[proof]: <proof image.gif>";
    let bytes = base64::engine::general_purpose::STANDARD
        .decode("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==")?;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("state.db");
        std::fs::write(dir.0.join("proof image.gif"), &bytes)?;
        let elsewhere = dir.0.join("elsewhere");
        std::fs::create_dir(&elsewhere)?;
        std::fs::write(
            elsewhere.join("proof image.gif"),
            b"wrong working directory",
        )?;
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dir.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "show it")?.run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        let check = |app: &Controller| -> anyhow::Result<()> {
            let session = app.view.as_ref().unwrap();
            let view = &session.runs[0].view;
            let rows = project_display_rows(&app.timeline, Some(session));
            let body = rows
                .iter()
                .find_map(|r| match r {
                    DisplayRow::Message { parts, .. }
                        if view.messages[parts[0].message].value.role == Role::Assistant =>
                    {
                        display_message_blocks(view, parts)
                            .into_iter()
                            .find_map(|b| {
                                if let ContentBlock::Text { text, .. } = b {
                                    Some(text)
                                } else {
                                    None
                                }
                            })
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(body, text);
            assert_eq!(reply_text(&rows, run, view), text);
            let pictures = MarkdownPictures::collect(&reply_markdown(&body));
            assert_eq!(pictures.pictures.len(), 1);
            assert_eq!(pictures.linked("proof image.gif"), Some(0));
            let original = app.repo.run_directory(run)?;
            let decoded = pictures.pictures[0].source.bytes(original.as_deref())?;
            assert_eq!(decoded, bytes);
            let (_, w, h) = raster_preview(&decoded, 384)?;
            assert_eq!((w, h), (1, 1));
            Ok(())
        };
        if harness == HarnessId::Codex {
            let mut parser = CodexParser::default();
            let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"root","turnId":"turn","itemId":"answer","delta":text}});
            app.receive_batch(run, &parser.parse(&delta))?;
            check(&app)?;
            let complete = json!({"method":"item/completed","params":{"threadId":"root","turnId":"turn","item":{"id":"answer","type":"agentMessage","text":text}}});
            app.receive_batch(run, &parser.parse(&complete))?;
        } else {
            let mut parser = ClaudeParser::default();
            for event in [
                json!({"type":"message_start","message":{"id":"answer"}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
            ] {
                app.receive_batch(
                    run,
                    &parser
                        .parse(&json!({"type":"stream_event","session_id":"root","event":event})),
                )?;
            }
            check(&app)?;
            app.receive_batch(run,&parser.parse(&json!({"type":"assistant","session_id":"root","message":{"id":"answer","content":[{"type":"text","text":text}]}})))?;
        }
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        app.set_working_directory(session, &elsewhere)?;
        check(&app)?;
        drop(app);
        check(&Controller::new(
            Repository::open(&db)?,
            HarnessRegistry::default(),
        )?)?;
    }
    Ok(())
}

#[test]
fn only_chats_shown_in_unfolded_panes_are_read_at_turn_end() -> anyhow::Result<()> {
    let dir = Workspace::new();
    let mut app = Controller::new(
        Repository::open(dir.0.join("read.db"))?,
        HarnessRegistry::default(),
    )?;
    let project = app.repo.add_project(dir.0.clone())?;
    let first = app.repo.create_session(project)?;
    let second = app.repo.create_session(project)?;
    let folded = app.repo.create_session(project)?;
    app.select_session(first)?;
    let mut peer = app.for_pane(Uuid::new_v4())?;
    peer.select_session(second)?;
    app.show_sessions(vec![first, second])?;
    let finished = AgentEvent::Finished {
        state: RunState::Completed,
        error: None,
    };
    for (id, harness) in [
        (first, HarnessId::Codex),
        (second, HarnessId::ClaudeCode),
        (folded, HarnessId::Codex),
    ] {
        peer.repo
            .selection(id, harness, "default".into(), ReasoningLevel::Default)?;
        let run = peer.repo.prepare(id, "hello")?.run_id;
        peer.receive(run, &finished)?;
        assert_eq!(peer.repo.session(id)?.unread, id == folded);
    }
    assert!(peer.mark_session_unread(second, true).is_err());
    let hidden = peer.repo.prepare(second, "next")?.run_id;
    // A workspace page, or a hidden window, shows none of the selected sessions.
    app.show_sessions(vec![])?;
    app.receive(hidden, &finished)?;
    assert!(peer.repo.session(second)?.unread);
    app.show_sessions(vec![second])?;
    peer.receive(hidden, &finished)?;
    assert!(
        !peer.repo.session(second)?.unread,
        "duplicate terminal delivery must not resurrect a read badge"
    );
    assert!(app.repo.session(folded)?.unread);
    assert_eq!(app.snapshot.active_session, Some(first));
    assert_eq!(peer.snapshot.active_session, Some(second));
    Ok(())
}

#[test]
fn read_receipts_survive_reopen_and_never_inherit_into_forks_or_reorder_chats() -> anyhow::Result<()>
{
    let dir = Workspace::new();
    let file = dir.0.join("read.db");
    let mut app = Controller::new(Repository::open(&file)?, HarnessRegistry::default())?;
    let project = app.repo.add_project(dir.0.clone())?;
    let chat = app.repo.create_session(project)?;
    let other = app.repo.create_session(project)?;
    let run = app.repo.prepare(chat, "hello")?.run_id;
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let stamp = app.repo.session(chat)?.updated_ms;
    app.mark_session_unread(chat, false)?;
    assert_eq!(app.repo.session(chat)?.updated_ms, stamp);
    app.mark_session_unread(chat, true)?;
    app.repo.draft(chat, "a pending edit".into())?;
    assert!(app.repo.session(chat)?.unread);
    let fork = app.repo.fork_session_through(chat, run)?;
    assert!(!app.repo.session(fork)?.unread);
    app.select_session(other)?;
    drop(app);

    let mut restored = Controller::new(Repository::open(&file)?, HarnessRegistry::default())?;
    assert!(
        restored
            .snapshot
            .sessions
            .iter()
            .find(|s| s.id == chat)
            .unwrap()
            .unread
    );
    restored.show_sessions(vec![chat])?;
    let saved = Repository::open_reader(&file)?.session(chat)?;
    assert!(!saved.unread);
    assert_eq!(saved.draft, "a pending edit");
    assert_eq!(saved.updated_ms, stamp);
    assert!(!restored.repo.session(other)?.unread);
    Ok(())
}

#[test]
fn automatic_retry_and_resumed_text_use_the_same_transcript_in_both_adapters() -> anyhow::Result<()>
{
    use fastvibe_app::presentation::{DisplayRow, project_display_rows, writing_row};
    use serde_json::json;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let dir = Workspace::new();
        let db = dir.0.join("retry.db");
        let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        let project = app.repo.add_project(dir.0.clone())?;
        let session = app.repo.create_session(project)?;
        app.repo
            .selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = app.repo.prepare(session, "hello")?.run_id;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        app.receive(
            run,
            &AgentEvent::StateChanged {
                state: RunState::Running,
                stop_reason: None,
            },
        )?;
        let mut codex = CodexParser::default();
        let mut claude = ClaudeParser::default();
        let parse = |codex: &mut CodexParser, claude: &mut ClaudeParser, a, b| match harness {
            HarnessId::Codex => codex.parse(&a),
            _ => claude.parse(&b),
        };
        for frame in [
            json!({"type":"message_start","message":{"id":"reply"}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ] {
            if harness == HarnessId::ClaudeCode {
                app.receive_batch(
                    run,
                    &claude
                        .parse(&json!({"type":"stream_event","session_id":"root","event":frame})),
                )?;
            }
        }
        let delta = |codex: &mut CodexParser, claude: &mut ClaudeParser, text| {
            parse(
                codex,
                claude,
                json!({"method":"item/agentMessage/delta","params":{"threadId":"root","itemId":"reply","delta":text}}),
                json!({"type":"stream_event","session_id":"root","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}}),
            )
        };
        app.receive_batch(run, &delta(&mut codex, &mut claude, "Hel"))?;
        let retries = parse(
            &mut codex,
            &mut claude,
            json!({"method":"error","params":{"threadId":"root","willRetry":true,"error":{"message":"timed out","request_id":"hidden"}}}),
            json!({"type":"system","subtype":"api_retry","session_id":"root","attempt":2,"max_retries":4,"error":"timed out"}),
        );
        app.receive_batch(run, &retries)?;
        let snapshot = app.view.as_ref().unwrap();
        let view = &snapshot.runs[0].view;
        let rows = project_display_rows(&app.timeline, Some(snapshot));
        assert_eq!(view.pending_retry, Some(0));
        assert_eq!(view.notices.len(), 1);
        assert_eq!(view.notices[0].value.text, "timed out");
        assert_eq!(
            view.notices[0].value.retry.unwrap().attempt,
            (harness == HarnessId::ClaudeCode).then_some(2)
        );
        assert!(matches!(
            rows.last(),
            Some(DisplayRow::Notice { index: 0, .. })
        ));
        assert!(writing_row(&rows, run, view).is_none());
        app.receive_batch(run, &delta(&mut codex, &mut claude, "lo"))?;
        let snapshot = app.view.as_ref().unwrap();
        let rows = project_display_rows(&app.timeline, Some(snapshot));
        assert_eq!(snapshot.runs[0].view.pending_retry, None);
        assert!(writing_row(&rows, run, &snapshot.runs[0].view).is_some());
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let settled = app.view.clone();
        let rows = project_display_rows(&app.timeline, settled.as_ref());
        assert_eq!(
            rows.iter()
                .filter(|r| matches!(r, DisplayRow::Notice { .. }))
                .count(),
            1
        );
        drop(app);
        let reopened = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        assert_eq!(reopened.view, settled);
        assert_eq!(
            project_display_rows(&reopened.timeline, reopened.view.as_ref()),
            rows
        );
    }
    Ok(())
}

#[test]
fn claude_per_block_envelopes_preserve_thoughts_and_reply_order_on_reopen() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, StepItem, project_display_rows, reply_text};
    use serde_json::json;
    for partial_events in [true, false] {
        let dir = Workspace::new();
        let db = dir.0.join("messages.db");
        let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        let project = app.repo.add_project(dir.0.clone())?;
        let session = app.repo.create_session(project)?;
        app.repo.selection(
            session,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        let run = app.repo.prepare(session, "hello")?.run_id;
        let mut parser = ClaudeParser::default();
        let stream = |event| json!({"type":"stream_event","session_id":"root","event":event});
        let mut deliver =
            |app: &mut Controller, frame| app.receive_batch(run, &parser.parse(&frame));
        if partial_events {
            deliver(
                &mut app,
                stream(json!({"type":"message_start","message":{"id":"answer"}})),
            )?;
        }
        let parts = [
            json!({"type":"thinking","thinking":"Checking","signature":"sig"}),
            json!({"type":"text","text":"First."}),
            json!({"type":"text","text":"Second."}),
        ];
        for (i, block) in parts.iter().enumerate() {
            if partial_events {
                deliver(
                    &mut app,
                    stream(json!({"type":"content_block_start","index":i,"content_block":block})),
                )?;
                deliver(
                    &mut app,
                    stream(json!({"type":"content_block_stop","index":i})),
                )?;
            }
            let snapshot = json!({"type":"assistant","uuid":format!("frame-{i}"),"session_id":"root",
                "message":{"id":"answer","stop_reason":null,"content":[block]}});
            deliver(&mut app, snapshot.clone())?;
            deliver(&mut app, snapshot)?;
            let messages = &app.view.as_ref().unwrap().runs[0].view.messages;
            let received: Vec<_> = messages
                .iter()
                .filter(|m| m.value.role == Role::Assistant)
                .collect();
            assert_eq!(received.len(), i + 1);
            assert!(matches!(
                received[0].value.blocks.as_slice(),
                [ContentBlock::Thinking { .. }]
            ));
            assert_eq!(received[i].value.id, format!("answer-{i}"));
        }
        // A cumulative snapshot and the final result echo neither append nor erase individual blocks.
        deliver(
            &mut app,
            json!({"type":"assistant","uuid":"full","session_id":"root","message":{"id":"answer","stop_reason":"end_turn","content":parts}}),
        )?;
        deliver(
            &mut app,
            json!({"type":"result","uuid":"result","session_id":"root","subtype":"success","result":"First.\n\nSecond."}),
        )?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let inspect = |c: &Controller| {
            let snapshot = c.view.as_ref().unwrap();
            let view = &snapshot.runs[0].view;
            let rows = project_display_rows(&c.timeline, Some(snapshot));
            let blocks = view
                .messages
                .iter()
                .filter(|m| m.value.role == Role::Assistant)
                .map(|m| (&m.value.id, &m.value.blocks))
                .collect::<Vec<_>>();
            assert_eq!(blocks.len(), 3, "{blocks:?}");
            assert!(
                matches!(blocks[0].1.as_slice(),[ContentBlock::Thinking { text,signature:Some(s) }] if text=="Checking" && s=="sig")
            );
            assert_eq!(blocks[1].1.as_slice(), [ContentBlock::text("First.")]);
            assert_eq!(blocks[2].1.as_slice(), [ContentBlock::text("Second.")]);
            assert!(rows.iter().any(|row|matches!(row, DisplayRow::StepGroup{items,..} if items.iter().any(|s|matches!(s,StepItem::Thinking{..})))));
            assert_eq!(reply_text(&rows, run, view).matches("First.").count(), 1);
            assert_eq!(reply_text(&rows, run, view).matches("Second.").count(), 1);
            rows
        };
        let rows = inspect(&app);
        drop(app);
        assert_eq!(
            inspect(&Controller::new(
                Repository::open(&db)?,
                HarnessRegistry::default()
            )?),
            rows
        );
    }
    Ok(())
}

#[test]
fn file_and_mixed_tool_results_keep_the_same_sections_after_reopening_either_harness()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        effective_tool_kind,
        tool_output::{ResultFormat, ResultPart, result_parts},
    };
    use serde_json::json;

    let workspace = Workspace::new();
    let db = workspace.0.join("results.db");
    let project = Repository::open(&db)?.add_project(workspace.0.clone())?;
    let source = "  fn 示例() {\n\tlet n = 2;\n}";
    let numbered = " 118→  fn 示例() {\n 119→\tlet n = 2;\n 120→}";
    let rich = json!([
        {"type":"text","text":"## Summary\n\n- first\n- second","citations":[{"title":"Reference","url":"https://example.org"}]},
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":"eA=="}},
        {"type":"text","text":"~~~~text\n  keep this\n\n~~~~"}
    ]);
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let repo = Repository::open(&db)?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "read and look up")?.run_id;
        let mut cursor = repo.session_view(session)?;
        let events = if harness == HarnessId::Codex {
            let mut parser = CodexParser::default();
            let item = json!({"type":"commandExecution","id":"read","command":"cat -n demo.rs",
                "commandActions":[{"type":"read","path":"demo.rs"}],"aggregatedOutput":numbered,"status":"completed"});
            let lookup = json!({"type":"mcpToolCall","id":"lookup","server":"docs","tool":"lookup","status":"completed",
                "result":{"content":rich}});
            [item, lookup]
                .into_iter()
                .flat_map(|item| {
                    parser.parse(&json!({"method":"item/completed",
                "params":{"threadId":"root","turnId":"turn","item":item}}))
                })
                .collect::<Vec<_>>()
        } else {
            let mut parser = ClaudeParser::default();
            let invocation = |id, name, input| {
                json!({"type":"assistant","session_id":"root","message":{"id":id,
                "content":[{"type":"tool_use","id":id,"name":name,"input":input}]}})
            };
            [invocation("read","Read",json!({"file_path":"demo.rs"})),
                json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":"read",
                    "content":format!("{numbered}\n\n<system-reminder>internal note</system-reminder>")}]},
                    "tool_use_result":{"type":"text","file":{"startLine":118,"content":format!("{source}\n")}}}),
                invocation("lookup","mcp__docs__lookup",json!({})),
                json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":"lookup","content":rich}]}})]
                .into_iter().flat_map(|frame| parser.parse(&frame)).collect()
        };
        for event in events {
            repo.apply(run, &event)?;
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let live = repo.session_view(session)?;
        for change in repo.session_changes(cursor.cursor, 100)?.changes {
            cursor.apply(&change)?;
        }
        assert_eq!(live, cursor);
        drop(repo);
        let restored = Repository::open(&db)?.session_view(session)?;
        assert_eq!(live, restored);
        for view in [&live, &restored] {
            let tools = &view.runs[0].view.tools;
            let get = |id| &tools.iter().find(|t| t.value.id == id).unwrap().value;
            let read = get("read");
            let kind = effective_tool_kind(read);
            assert_eq!(kind, ToolKind::Read);
            let parts = result_parts(read);
            let [ResultPart::Block(0, ContentBlock::Text { text, .. })] = parts.as_slice() else {
                panic!("expected one file section")
            };
            let file = ResultFormat::for_tool(&kind, read).present(text);
            assert_eq!(file.copy, source);
            assert!(file.markdown.starts_with("```rs startLine=118\n"));
            let lookup = get("lookup");
            let parts = result_parts(lookup);
            let [
                ResultPart::Block(0, ContentBlock::Text { text, citations }),
                ResultPart::Block(1, ContentBlock::Image(_)),
                ResultPart::Block(2, ContentBlock::Text { text: fenced, .. }),
            ] = parts.as_slice()
            else {
                panic!("expected prose, image, and code once in wire order")
            };
            let format = ResultFormat::for_tool(&effective_tool_kind(lookup), lookup);
            assert_eq!(
                format.present(text).markdown,
                "## Summary\n\n- first\n- second"
            );
            assert_eq!(citations[0].title.as_deref(), Some("Reference"));
            assert_eq!(format.present(fenced).copy, "  keep this\n");
        }
    }
    Ok(())
}

#[test]
fn file_citations_replay_with_the_same_label_and_original_file_in_both_harnesses()
-> anyhow::Result<()> {
    use fastvibe_app::presentation::{
        file_refs::{FileRef, citations},
        project_display_rows, reply_text,
    };
    use fastvibe_core::worktree::{browser, mentions::project_paths};
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("history.db");
    let old = dir.0.join("source");
    let new = dir.0.join("next");
    for (path, contents) in [
        (&old, "first\noriginal lines\n"),
        (&new, "other checkout\n"),
    ] {
        std::fs::create_dir(path)?;
        std::fs::write(path.join("notes.md"), contents)?;
    }
    let repo = Repository::open(&db)?;
    let project = repo.add_project(old.clone())?;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    let markdown = "查看 [notes.md:2](notes.md:2)";
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let session = app.repo.create_session(project)?;
        app.repo
            .selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        app.set_working_directory(session, &old)?;
        let run = app.repo.prepare(session, "where?")?.run_id;
        let thread = session.to_string();
        app.receive(run, &AgentEvent::SessionReady(thread.clone()))?;
        let verify = |app: &Controller| -> anyhow::Result<()> {
            let view = app.view.as_ref().unwrap();
            let rows = project_display_rows(&app.timeline, Some(view));
            assert_eq!(reply_text(&rows, run, &view.runs[0].view), markdown);
            let origin = app.repo.run_directory(run)?.unwrap();
            let index = project_paths(&origin)?;
            let file = FileRef::known("notes.md:2", &origin, &index, false).unwrap();
            assert_eq!(file.lines, Some((2, 2)));
            assert!(
                matches!(browser::file(&origin,std::path::Path::new(&file.path))?,browser::Preview::Text{value,..} if value=="first\noriginal lines\n")
            );
            Ok(())
        };
        let frames = if harness == HarnessId::Codex {
            let mut parser = CodexParser::default();
            let delta = "查看 :codex-file-citation{path=";
            app.receive_batch(run,&parser.parse(&json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"itemId":"reply","delta":delta}})))?;
            let partial = app.view.as_ref().unwrap().runs[0]
                .view
                .messages
                .iter()
                .find(|m| m.value.role == Role::Assistant)
                .unwrap();
            assert!(
                matches!(&partial.value.blocks[0],ContentBlock::Text{text,..} if citations(text,true)=="查看 ")
            );
            parser.parse(&json!({"method":"item/completed","params":{"threadId":thread,"item":{"id":"reply","type":"agentMessage","phase":"final_answer","text":"查看 :codex-file-citation{path=notes.md line_range_start=2}"}}}))
        } else {
            ClaudeParser::default().parse(&json!({"type":"assistant","session_id":thread,"message":{"id":"reply","content":[{"type":"text","text":markdown}]}}))
        };
        app.receive_batch(run, &frames)?;
        app.receive(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        verify(&app)?;
        app.set_working_directory(session, &new)?;
        drop(app);
        app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
        verify(&app)?;
    }
    Ok(())
}

#[test]
fn composer_uses_the_measured_window_only_for_its_current_project_model_and_request()
-> anyhow::Result<()> {
    use fastvibe_core::{harness::context::ContextReport, repository::ContextSnapshot};
    let workspace = Workspace::new();
    let db = workspace.0.join("context.sqlite");
    let boot = || -> anyhow::Result<Controller> {
        let mut registry = HarnessRegistry::default();
        for driver in default_harnesses() {
            registry.register(driver)?;
        }
        Controller::new(Repository::open(&db)?, registry)
    };
    let mut app = boot()?;
    let project = app.repo.add_project(workspace.0.clone())?;
    let chat = app.repo.create_session(project)?;
    app.repo.selection(
        chat,
        HarnessId::ClaudeCode,
        "chosen".into(),
        ReasoningLevel::Default,
    )?;
    let id = app.repo.prepare(chat, "first")?.run_id;
    app.receive(id, &AgentEvent::SessionReady("root".into()))?;
    app.receive(
        id,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let key = app.context_key().unwrap();
    assert_eq!(app.tray_context().usage.used, None);
    app.store_context(ContextSnapshot {
        sequence: app.view.as_ref().unwrap().cursor.sequence,
        requested_ms: 42,
        key,
        report: ContextReport {
            used: 25,
            window: 100,
            model: Some("resolved".into()),
            parts: vec![],
        },
    })?;
    assert_eq!(app.tray_context().usage.percent(), Some(25));
    assert_eq!(app.tray_context().model, Some("resolved"));
    drop(app);
    let mut app = boot()?;
    assert_eq!(app.tray_context().usage.percent(), Some(25));
    let other = app.repo.create_session(project)?;
    app.reload_selection()?;
    assert_eq!(app.active().unwrap().id, other);
    assert!(app.measured_context().is_none());
    assert!(app.tray_context().usage.percent().is_none());
    app.repo.select_session(chat)?;
    app.reload_selection()?;
    app.repo.selection(
        chat,
        HarnessId::ClaudeCode,
        "different".into(),
        ReasoningLevel::Default,
    )?;
    app.refresh()?;
    assert!(app.measured_context().is_none());
    assert!(app.tray_context().usage.percent().is_none());
    app.repo.selection(
        chat,
        HarnessId::ClaudeCode,
        "chosen".into(),
        ReasoningLevel::Default,
    )?;
    app.refresh()?;
    let next = app.repo.prepare(chat, "second")?.run_id;
    app.receive(next, &AgentEvent::SessionReady("root".into()))?;
    assert!(app.tray_context().usage.percent().is_none());
    let mut parser = ClaudeParser::default();
    app.receive_batch(next,&parser.parse(&serde_json::json!({"type":"assistant","session_id":"root",
        "message":{"id":"reply","model":"chosen","usage":{"input_tokens":51,"output_tokens":2},"content":[{"type":"text","text":"Hi"}]}})))?;
    assert_eq!(app.tray_context().usage.used, Some(53));
    let measured = app.context_key().unwrap();
    app.store_context(ContextSnapshot {
        sequence: app.view.as_ref().unwrap().cursor.sequence,
        requested_ms: 100,
        key: measured,
        report: ContextReport {
            used: 50,
            window: 1000,
            model: Some("chosen".into()),
            parts: vec![],
        },
    })?;
    assert_eq!(app.tray_context().usage.used, Some(53));
    assert_eq!(app.tray_context().usage.window, Some(1000));
    app.receive_batch(next,&parser.parse(&serde_json::json!({"type":"assistant","session_id":"root",
        "message":{"id":"more","model":"chosen","usage":{"input_tokens":90,"output_tokens":2},"content":[{"type":"text","text":"Done"}]}})))?;
    assert_eq!(app.tray_context().usage.used, Some(92));
    assert_eq!(app.tray_context().usage.window, Some(1000));
    app.receive(
        next,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let folder = workspace.0.join("another");
    std::fs::create_dir(&folder)?;
    app.repo.set_working_directory(chat, &folder)?;
    app.reload_selection()?;
    assert!(app.context_key().is_none());
    assert!(app.measured_context().is_none());
    assert!(app.tray_context().usage.used.is_none());
    let fresh = app
        .repo
        .prepare(chat, "first turn in the new folder")?
        .run_id;
    app.refresh()?;
    assert!(app.tray_context().usage.used.is_none());
    assert!(app.tray_context().usage.window.is_none());
    app.receive(fresh, &AgentEvent::SessionReady("new-folder".into()))?;
    assert_eq!(app.context_key().unwrap().request_tokens, None);
    assert!(app.tray_context().usage.percent().is_none());
    // Some providers send a nominal capacity with a zero count. The direct context
    // report measures both values for the selected model, including on history reload.
    app.receive(
        fresh,
        &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Usage(UsageView {
            id: "placeholder".into(),
            scope: UsageScope::Message,
            model: Some("chosen".into()),
            tokens: TokenUsage {
                total: Some(0),
                ..Default::default()
            },
            context_window: Some(1000),
            cost_usd: None,
            max_output_tokens: None,
            duration_ms: None,
        })))),
    )?;
    app.receive(
        fresh,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let key = app.context_key().unwrap();
    assert_eq!(
        (key.request_tokens, key.request_window),
        (Some(0), Some(1000))
    );
    app.store_context(ContextSnapshot {
        key,
        sequence: app.view.as_ref().unwrap().cursor.sequence,
        requested_ms: 123,
        report: ContextReport {
            used: 100,
            window: 200,
            model: Some("chosen".into()),
            parts: vec![],
        },
    })?;
    assert_eq!(app.tray_context().usage.percent(), Some(50));
    drop(app);
    assert_eq!(boot()?.tray_context().usage.percent(), Some(50));
    Ok(())
}

#[cfg(unix)]
#[test]
fn visible_live_context_is_shared_and_the_meter_keeps_its_last_measurement_after_completion()
-> anyhow::Result<()> {
    use fastvibe_app::controller::LiveContextRead;
    use std::os::unix::fs::PermissionsExt;

    let dir = Workspace::new();
    let executable = dir.0.join("fake-cli");
    std::fs::write(
        &executable,
        include_str!("../../fastvibe-core/tests/fixtures/fake_harness.py"),
    )?;
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))?;
    let mut registry = HarnessRegistry::default();
    registry.register(Arc::new(ClaudeCodeHarness {
        executable: executable.to_string_lossy().into_owned(),
    }))?;
    let db = dir.0.join("state.db");
    let mut host = Controller::new(Repository::open(&db)?, registry)?;
    let project = host.add_project(dir.0.clone())?;
    let chat = host.new_session()?;
    host.choose(
        HarnessId::ClaudeCode,
        "default".into(),
        ReasoningLevel::Default,
    )?;
    let now = Instant::now();
    let (run, events) = host.submit("context report")?;
    host.show_sessions(vec![chat])?;
    assert!(
        host.due_live_context_reads(now, 100).is_empty(),
        "the transport has not reported its session"
    );
    loop {
        let event = receive(&events);
        host.receive(run, &event)?;
        if matches!(event, AgentEvent::SessionReady(_)) {
            break;
        }
    }
    let mut pane = host.for_pane(Uuid::new_v4())?;
    pane.repo.create_session(project)?;
    pane.reload_selection()?;
    assert_ne!(pane.snapshot.active_session, Some(chat));

    host.show_sessions(vec![])?;
    assert!(pane.due_live_context_reads(now, 100).is_empty());
    host.show_sessions(vec![chat])?;
    let mut jobs = pane.due_live_context_reads(now, 100);
    assert_eq!(jobs.len(), 1);
    assert_eq!(host.live_context_status(), (true, None));
    assert!(host.due_live_context_reads(now, 101).is_empty());
    let finish = |controller: &mut Controller, job: LiveContextRead, at| -> anyhow::Result<()> {
        let result = job.result.map_err(anyhow::Error::msg)?.recv_blocking()?;
        controller.finish_live_context(job.key, job.sequence, job.requested_ms, result, at);
        Ok(())
    };
    finish(&mut pane, jobs.pop().unwrap(), now)?;
    assert_eq!(
        host.live_context_status(),
        (false, Some("Report unavailable".into()))
    );
    let later = now + Duration::from_secs(2);
    assert!(
        host.due_live_context_reads(later, 101).is_empty(),
        "failed reads back off"
    );
    assert!(host.retry_live_context());
    let mut jobs = host.due_live_context_reads(later, 102);
    assert_eq!(jobs.len(), 1);
    finish(&mut host, jobs.pop().unwrap(), later)?;
    assert_eq!(host.live_context_status(), (false, None));
    assert_eq!(host.tray_context().usage.percent(), Some(40));
    drain(&mut host, run, &events);
    assert!(
        host.due_live_context_reads(later + Duration::from_secs(3), 110)
            .is_empty()
    );
    assert_eq!(host.tray_context().usage.percent(), Some(40));
    assert!(
        host.measured_context()
            .is_some_and(|snapshot| snapshot.key.live)
    );

    host.reload_selection()?;
    assert_eq!(host.tray_context().usage.percent(), Some(40));
    Ok(())
}

#[test]
fn archiving_a_batch_closes_each_exact_run_before_its_queue_can_advance() -> anyhow::Result<()> {
    use fastvibe_core::repository::SessionEdit;
    let (_dir, mut app, _) = setup(Mode::Wait);
    let first = app.active().unwrap().id;
    let (one, rx_one) = app.submit("first")?;
    app.repo.queue_text(first, "queued")?;
    let second = app.new_session()?;
    let (two, rx_two) = app.submit("second")?;
    let idle = app.new_session()?;
    let ids = [second, idle, first];
    let plan = app.archive_plan(&ids)?;
    assert_eq!(plan.running_count(), 2);
    let mut batch = app.begin_archive(&plan)?;
    assert!(app.repo.session(idle)?.archived);
    assert!(app.running()[&one].stopping && app.running()[&two].stopping);
    assert!(!app.repo.session(first)?.archived);
    batch.settled(&app, Uuid::new_v4())?;
    drain(&mut app, one, &rx_one);
    batch.settled(&app, one)?;
    assert!(app.repo.session(first)?.archived);
    assert!(!app.repo.session(second)?.archived);
    assert!(!batch.is_finished());
    drain(&mut app, two, &rx_two);
    batch.settled(&app, two)?;
    assert!(batch.is_finished());
    assert_eq!(batch.archived, [idle, first, second]);
    app.repo
        .edit_sessions(&batch.archived, SessionEdit::Archive(false))?;
    assert!(app.next_queued(first)?.is_none());
    assert_eq!(app.repo.session(first)?.queue[0].prompt, "queued");
    Ok(())
}

#[test]
fn archive_confirmation_does_not_stop_a_replacement_turn_or_archive_its_peers() -> anyhow::Result<()>
{
    let (_dir, mut app, _) = setup(Mode::Wait);
    let live = app.active().unwrap().id;
    let idle = app.new_session()?;
    app.select_session(live)?;
    let (one, rx) = app.submit("first")?;
    let plan = app.archive_plan(&[idle, live])?;
    app.stop(one)?;
    drain(&mut app, one, &rx);
    let (two, rx) = app.submit("replacement")?;
    assert!(app.begin_archive(&plan).is_err());
    assert!(!app.repo.session(idle)?.archived);
    assert!(!app.running()[&two].stopping);
    assert!(app.stop_sessions(&[live, idle]).is_err());
    assert!(!app.running()[&two].stopping);
    app.show_sessions(vec![live])?;
    assert!(app.mark_sessions_unread(&[idle, live], true).is_err());
    assert!(!app.repo.session(idle)?.unread);
    app.stop_sessions(&[live])?;
    drain(&mut app, two, &rx);
    Ok(())
}

#[test]
fn archive_waits_for_a_side_answer_as_well_as_the_main_turn() -> anyhow::Result<()> {
    let (_dir, mut app, _) = setup(Mode::Wait);
    let session = app.active().unwrap().id;
    let (main, rx) = app.submit("main")?;
    let main_only = app.archive_plan(&[session])?;
    let (side, side_rx) = app.ask_side(session, "follow-up", "")?;
    assert!(app.begin_archive(&main_only).is_err());
    assert!(app.delete_listed_sessions(&[session]).is_err());
    let both = app.archive_plan(&[session])?;
    assert_eq!(both.running_count(), 2);
    let mut batch = app.begin_archive(&both)?;
    let peer = app.for_pane(Uuid::new_v4())?;
    assert!(peer.archiving(session));
    assert!(peer.ask_side(session, "new reply", "").is_err());
    assert!(app.begin_archive(&both).is_err());
    drain(&mut app, main, &rx);
    batch.settled(&app, main)?;
    assert!(!app.repo.session(session)?.archived);
    loop {
        let event = receive(&side_rx);
        let done = matches!(event, AgentEvent::Finished { .. });
        app.receive_side(side, &[event])?;
        if done {
            break;
        }
    }
    batch.settled(&app, side)?;
    assert!(!peer.archiving(session));
    assert_eq!(batch.archived, [session]);
    assert!(batch.is_finished());
    Ok(())
}

#[test]
fn fork_job_is_shared_by_panes_and_leaves_selection_to_the_caller() -> anyhow::Result<()> {
    use fastvibe_core::repository::ForkLocation;
    let (_dir, mut app, _) = setup(Mode::Complete);
    let source = app.active().unwrap().id;
    let (run, events) = app.submit("fork this turn")?;
    drain(&mut app, run, &events);
    let peer = app.for_pane(Uuid::new_v4())?;

    let cancelled = app.prepare_fork_job(source, run, ForkLocation::Same)?;
    assert!(peer.forking(source));
    assert_eq!(peer.forking_run(source), Some(run));
    assert!(
        peer.prepare_fork_job(source, run, ForkLocation::Same)
            .is_err()
    );
    drop(cancelled);
    assert!(!peer.forking(source));
    assert_eq!(peer.forking_run(source), None);
    assert_eq!(app.repo.snapshot()?.sessions.len(), 1);

    let fork = peer.prepare_fork_job(source, run, ForkLocation::Same)?()?;
    assert!(!app.forking(source));
    assert_eq!(app.repo.snapshot()?.active_session, Some(source));
    assert_eq!(peer.repo.snapshot()?.active_session, Some(source));
    assert_eq!(peer.repo.session_view(fork)?.runs.len(), 1);
    Ok(())
}

#[test]
fn confirmed_deletion_reserves_the_original_chats_while_their_worktrees_are_reviewed()
-> anyhow::Result<()> {
    let (dir, mut app, _) = setup(Mode::Wait);
    let first = app.active().unwrap().id;
    let second = app.new_session()?;
    let mut peer = app.for_pane(Uuid::new_v4())?;
    peer.select_session(first)?;

    let pending = app.begin_deletion(&[first], false)?;
    assert!(peer.begin_deletion(&[first], false).is_err());
    assert!(peer.submit("new reply").is_err());
    assert!(peer.ask_side(first, "side reply", "").is_err());
    assert!(peer.set_working_directory(first, &dir.0).is_err());
    assert!(peer.begin_archive(&peer.archive_plan(&[first])?).is_err());
    assert!(peer.repo.session(first).is_ok());
    drop(pending);
    assert!(peer.session_closing(first).is_none());

    app.repo.archive(first, false, true)?;
    assert!(peer.begin_deletion(&[first], false).is_err());
    peer.begin_deletion(&[first], true)?.finish(&app)?;
    assert!(app.repo.session(first).is_err());
    assert!(app.repo.session(second).is_ok());
    assert!(app.session_closing(first).is_none());
    Ok(())
}

#[test]
fn approval_mode_is_scoped_to_the_driver_and_full_access_to_the_selected_chat() -> anyhow::Result<()>
{
    let dir = Workspace::new();
    let db = dir.0.join("state.db");
    let mut registry = HarnessRegistry::default();
    for driver in default_harnesses() {
        registry.register(driver)?;
    }
    let mut app = Controller::new(Repository::open(&db)?, registry)?;
    let project = app.add_project(dir.0.clone())?;
    let first = app.repo.create_session(project)?;
    app.select_session(first)?;
    app.set_approval_mode(first, "read-only")?;
    assert!(app.set_approval_mode(first, "acceptEdits").is_err());
    app.set_approval_mode(first, "agent")?;
    let second = app.new_session()?;
    assert_eq!(
        app.repo.session(second)?.config["approval_mode"],
        ConfigValue::String("agent".into())
    );
    app.set_approval_mode(second, "auto")?;
    let third = app.new_session()?;
    assert!(
        !app.repo
            .session(third)?
            .config
            .contains_key("approval_mode")
    );
    app.select_session(second)?;
    app.choose(
        HarnessId::ClaudeCode,
        "default".into(),
        ReasoningLevel::Default,
    )?;
    assert!(
        !app.repo
            .session(second)?
            .config
            .contains_key("approval_mode")
    );
    assert!(
        app.repo
            .set_approval_mode(second, HarnessId::Codex, "agent")
            .is_err()
    );
    app.set_approval_mode(second, "claude-auto")?;
    assert!(app.set_approval_mode(second, "agent").is_err());
    let prepared = app.repo.prepare(second, "settings")?;
    assert!(app.set_approval_mode(second, "ask").is_err());
    assert_eq!(
        prepared.request.config["approval_mode"],
        ConfigValue::String("claude-auto".into())
    );
    drop(app);
    let db = Repository::open(db)?;
    assert_eq!(
        db.session(first)?.config["approval_mode"],
        ConfigValue::String("agent".into())
    );
    assert_eq!(
        db.session(second)?.config["approval_mode"],
        ConfigValue::String("claude-auto".into())
    );
    assert!(!db.session(third)?.config.contains_key("approval_mode"));
    Ok(())
}

#[test]
fn automatic_reviews_update_one_neutral_step_across_streaming_and_reopen() -> anyhow::Result<()> {
    use fastvibe_app::presentation::{DisplayRow, StepIcon, StepItem, project_display_rows};
    use serde_json::json;
    let dir = Workspace::new();
    let db = dir.0.join("state.db");
    let mut app = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    let project = app.add_project(dir.0.clone())?;
    let session = app.repo.create_session(project)?;
    app.select_session(session)?;
    let run = app.repo.prepare(session, "review")?.run_id;
    let mut parser = CodexParser::default();
    let frame = |finished, status| {
        json!({
            "method": if finished {"item/autoApprovalReview/completed"} else {"item/autoApprovalReview/started"},
            "params":{"threadId":"root","turnId":"turn","reviewId":"private-review-id",
                "targetItemId":"command","startedAtMs":1000,"completedAtMs":if finished {Some(1260)} else {None},
                "action":{"type":"command", "command":"echo hello","cwd":"/tmp"},
                "review":{"status":status,"riskLevel":if finished {Some("medium")} else {None},
                    "rationale":if finished {Some("需要用户授权")} else {None}}}
        })
    };
    let activities = |app: &Controller| {
        let view = app.view.as_ref().unwrap();
        let state = &view.runs[0].view;
        let rows = project_display_rows(&app.timeline, Some(view));
        rows.into_iter()
            .filter_map(|r| match r {
                DisplayRow::StepGroup { items, .. } => Some(items),
                _ => None,
            })
            .flatten()
            .filter_map(|step| match step {
                StepItem::Activity { index, .. } => Some(state.activities[index].value.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let start = frame(false, "inProgress");
    app.receive_batch(run, &parser.parse(&start))?;
    let live = activities(&app);
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].state, TaskState::Running);
    assert_eq!(live[0].title, "审查命令权限");
    let end = frame(true, "denied");
    for event in [&end, &end, &start] {
        app.receive_batch(run, &parser.parse(event))?;
    }
    let completed = activities(&app);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].state, TaskState::Blocked);
    assert_eq!(
        completed[0].detail.as_deref(),
        Some("已拒绝 · 中等风险\n\n需要用户授权")
    );
    assert_eq!(
        completed[0].progress.as_ref().unwrap().elapsed_ms,
        Some(260)
    );
    assert_eq!(
        StepIcon::for_activity(&completed[0]),
        StepIcon::ApprovalReview
    );
    let mut unfinished = start;
    unfinished["params"]["reviewId"] = json!("second-private-id");
    app.receive_batch(run, &parser.parse(&unfinished))?;
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )?;
    let settled = activities(&app);
    assert_eq!(settled.len(), 2);
    assert_eq!(settled[0], completed[0]);
    assert_eq!(settled[1].state, TaskState::Interrupted);
    drop(app);
    let reopened = Controller::new(Repository::open(&db)?, HarnessRegistry::default())?;
    assert_eq!(activities(&reopened), settled);
    Ok(())
}

#[test]
fn account_reads_replace_history_but_keep_newer_live_updates_on_replay() -> anyhow::Result<()> {
    let repo = Repository::memory()?;
    let proj = repo.add_project(std::env::temp_dir())?;
    let chat = repo.create_session(proj)?;
    let run = repo.prepare(chat, "test")?.run_id;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    let window = |id: &str, used: f64| RateLimit {
        id: id.into(),
        pool: None,
        label: None,
        used_percent: Some(used),
        resets_at: None,
        window_minutes: None,
        status: None,
    };
    let report = limits::LimitReport {
        plan: None,
        windows: vec![window("primary", 75.), window("reviews/primary", 75.)],
    };
    let apply = |app: &Controller, scope: Scope, w: RateLimit| {
        app.repo.apply(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent {
                scope,
                change: Change::RateLimits(vec![w]),
            })),
        )
    };
    apply(&app, Scope::default(), window("primary", 40.))?;
    app.refresh()?;
    let cursor = app.view.as_ref().unwrap().cursor.sequence;
    let empty = limits::LimitReport::default();
    assert!(
        app.account_limits(HarnessId::Codex, Some((cursor, &empty)), 10)
            .is_empty()
    );
    assert_eq!(
        app.account_limits(HarnessId::Codex, None, 10)[0].used_percent,
        Some(40.)
    );
    apply(&app, Scope::default(), window("primary", 40.))?;
    apply(
        &app,
        Scope {
            parent_tool_use_id: Some("child".into()),
            ..Default::default()
        },
        window("reviews/primary", 99.),
    )?;
    apply(
        &app,
        Scope::default(),
        RateLimit {
            resets_at: Some(0.01),
            ..window("expired", 99.)
        },
    )?;
    let verify = |app: &Controller| {
        let result = app.account_limits(HarnessId::Codex, Some((cursor, &report)), 10);
        assert_eq!(result, [&window("primary", 40.), &report.windows[1]]);
    };
    app.refresh()?;
    verify(&app);
    app.reload_selection()?;
    verify(&app);
    Ok(())
}

#[test]
fn begin_new_chat_defers_session_creation_until_needed_and_keeps_model_defaults()
-> anyhow::Result<()> {
    let (_dir, mut app, _) = setup(Mode::Complete);
    let other_dir = Workspace::new();
    let project = app.snapshot.active_project.unwrap();
    let first = app.snapshot.active_session.unwrap();
    let other_project = app.repo.add_project(other_dir.0.clone())?;
    app.select_session(first)?;
    let driver = HarnessId::new("opencode-test").unwrap();
    app.choose(driver, "test-model".into(), ReasoningLevel::High)?;
    assert_eq!(app.snapshot.sessions.len(), 1);

    app.begin_new_chat()?;
    assert_eq!(app.snapshot.active_session, None);
    assert_eq!(app.snapshot.active_project, Some(project));
    assert_eq!(app.snapshot.sessions.len(), 1);
    let defaults = app.draft_defaults().expect("draft defaults retained");
    assert_eq!(defaults.harness, driver);
    assert_eq!(defaults.model, "test-model");
    assert_eq!(defaults.reasoning, ReasoningLevel::High);

    app.begin_new_chat_in(Some(other_project))?;
    assert_eq!(app.snapshot.active_session, None);
    assert_eq!(app.snapshot.active_project, Some(other_project));
    assert_eq!(app.snapshot.sessions.len(), 1);

    let created = app.new_session()?;
    assert_eq!(app.snapshot.active_session, Some(created));
    assert_eq!(app.snapshot.sessions.len(), 2);
    let session = app.active().expect("created session");
    assert_eq!(session.project_id, other_project);
    assert_eq!(session.harness, driver);
    assert_eq!(session.model, "test-model");
    assert_eq!(session.reasoning, ReasoningLevel::High);
    assert!(app.draft_defaults().is_none());
    Ok(())
}
