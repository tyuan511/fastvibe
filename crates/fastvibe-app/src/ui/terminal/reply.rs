//! User-initiated commands in assistant replies, scoped to their conversation's PTY.
use super::*;
use fastvibe_app::presentation::{TerminalReport, runnable_command};

#[derive(Clone)]
pub(in crate::ui) struct Command {
    pub text: SharedString,
    pub transcript: bool,
    language: SharedString,
}

impl Command {
    pub(in crate::ui) fn from_block(language: &str, code: &str) -> Option<Self> {
        let language = language.to_ascii_lowercase();
        let transcript = matches!(
            language.as_str(),
            "console" | "shell-session" | "shellsession"
        );
        if !(transcript
            || matches!(language.as_str(), "sh" | "bash" | "zsh" | "shell")
            || cfg!(windows)
                && matches!(
                    language.as_str(),
                    "powershell" | "ps1" | "pwsh" | "cmd" | "bat"
                ))
        {
            return None;
        }
        let normalized;
        let code = if code.contains("\r\n") {
            normalized = code.replace("\r\n", "\n");
            normalized.as_str()
        } else {
            code
        };
        let text = if transcript {
            code.split('\n')
                .filter_map(|s| s.strip_prefix("$ "))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            code.to_owned()
        };
        Some(Self {
            text: text.into(),
            transcript,
            language: language.into(),
        })
    }

    fn key(&self) -> (SharedString, SharedString) {
        let language = if self.transcript {
            "shell".into()
        } else {
            self.language.clone()
        };
        (language, self.text.clone())
    }

    pub(in crate::ui) fn runnable(&self) -> bool {
        runnable_command(&self.text)
    }

    fn program(&self) -> CommandBuilder {
        let program = match self.language.as_ref() {
            "sh" | "bash" | "zsh" | "pwsh" => self.language.to_string(),
            "powershell" | "ps1" => "powershell".into(),
            "cmd" | "bat" => "cmd.exe".into(),
            _ if cfg!(windows) => "sh".into(),
            _ => std::env::var("SHELL")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/bin/sh".into()),
        };
        let mut cmd = CommandBuilder::new(program);
        match self.language.as_ref() {
            "powershell" | "ps1" | "pwsh" => cmd.args(["-NoLogo", "-Command"]),
            "cmd" | "bat" => cmd.args(["/D", "/C"]),
            _ => cmd.arg("-c"),
        }
        cmd.arg(self.text.as_ref());
        cmd
    }
}

#[derive(Clone)]
pub(in crate::ui) struct RunRef {
    pub id: Uuid,
    pub number: usize,
    pub notify: bool,
}

pub(super) struct Running {
    pub reference: RunRef,
    pub command: SharedString,
    pub started: std::time::Instant,
    pub finished: Option<std::time::Instant>,
    host: WeakEntity<App>,
    window: AnyWindowHandle,
}

impl TerminalPane {
    pub(in crate::ui) fn reply_output(&self) -> String {
        // Reading the user's scroll position would report old output. Use the latest screen.
        if self.parser.screen().scrollback() == 0 {
            return self.parser.screen().contents().trim_end().to_owned();
        }
        let mut screen = self.parser.screen().clone();
        screen.set_scrollback(0);
        screen.contents().trim_end().to_owned()
    }

    pub(super) fn finish_reply(&mut self, status: &str, cx: &mut Context<Self>) {
        let Some(run) = self.reply.as_mut() else {
            return;
        };
        if run.finished.is_some() {
            return;
        }
        run.finished = Some(std::time::Instant::now());
        if !run.reference.notify {
            return;
        }
        let (host, window, terminal, command) = (
            run.host.clone(),
            run.window,
            run.reference.id,
            run.command.to_string(),
        );
        let session = self.session;
        let output = self.reply_output();
        let start = output.char_indices().rev().nth(4095).map_or(0, |(i, _)| i);
        let report = TerminalReport {
            terminal,
            command,
            directory: self.cwd.clone(),
            status: status.to_owned(),
            output: output[start..].to_owned(),
        };
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, cx| {
                let _ = host.update(cx, |app, cx| {
                    match app.controller.repo.queue_text(session, &report.prompt()) {
                        Ok(_) => {
                            app.advance_queue(session, w, cx);
                            app.reload_pane(w, cx);
                            app.refresh_pane_views(Some(session), false, w, cx);
                            cx.notify();
                        }
                        Err(e) => app.report(e, w, cx),
                    }
                });
            });
        });
    }
}

impl App {
    pub(in crate::ui) fn can_run_reply(&self, session: Uuid, run: Uuid) -> bool {
        self.controller
            .active()
            .is_some_and(|s| s.id == session && !s.archived)
            && self
                .controller
                .view
                .as_ref()
                .is_some_and(|v| v.runs.iter().any(|r| r.run_id == run))
            && !self.switch_in_progress_here()
            && self.controller.session_closing(session).is_none()
            && !self.controller.preparing_checkout(session)
    }

    pub(in crate::ui) fn reply_terminal(
        &self,
        session: Uuid,
        command: &Command,
    ) -> Option<(RunRef, Option<Entity<TerminalPane>>)> {
        let all = self.terminal_panes.borrow();
        let tabs = all.get(&session)?;
        let reference = tabs.replies.get(&command.key())?.clone();
        let pane = tabs
            .entries
            .iter()
            .find(|(n, _)| *n == reference.number)
            .map(|(_, p)| p.clone());
        Some((reference, pane))
    }

    pub(in crate::ui) fn run_reply_command(
        &mut self,
        session: Uuid,
        run: Uuid,
        command: &Command,
        notify: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_run_reply(session, run) || !command.runnable() {
            return;
        }
        if self
            .reply_terminal(session, command)
            .and_then(|(_, p)| p)
            .is_some_and(|p| !p.read(cx).exited)
        {
            return;
        }
        let cwd = self
            .controller
            .active()
            .expect("checked session")
            .working_directory
            .clone();
        let (process, rx) = match Process::start(&cwd, command.program()) {
            Ok(pty) => pty,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        };
        let owner = cx.weak_entity();
        let host = self.panes.host().unwrap_or_else(|| owner.clone());
        let height = self.pane_height();
        let pane = cx.new(|cx| TerminalPane::new(process, rx, cwd, owner, session, height, cx));
        let mut all = self.terminal_panes.borrow_mut();
        let tabs = all.entry(session).or_default();
        let reference = RunRef {
            id: Uuid::new_v4(),
            number: tabs.next_number,
            notify,
        };
        tabs.replies.insert(command.key(), reference.clone());
        // Running from a reply leaves the terminal drawer where the user put it.
        let visible = tabs.visible;
        let selected = tabs.selected;
        tabs.push(pane.clone());
        tabs.visible = visible;
        if visible {
            tabs.selected = selected;
        }
        drop(all);
        pane.update(cx, |p, _| {
            p.reply = Some(Running {
                reference,
                command: command.text.clone(),
                started: std::time::Instant::now(),
                finished: None,
                host,
                window: w.window_handle(),
            })
        });
        self.remeasure_transcript_run(run, cx);
        cx.notify();
    }

    pub(in crate::ui) fn open_reply_terminal(
        &mut self,
        session: Uuid,
        id: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let number = self.terminal_panes.borrow().get(&session).and_then(|tabs| {
            tabs.entries
                .iter()
                .find(|(_, p)| {
                    p.read(cx)
                        .reply
                        .as_ref()
                        .is_some_and(|r| r.reference.id == id)
                })
                .map(|(n, _)| *n)
        });
        if let Some(n) = number {
            self.select_terminal(session, n, w, cx)
        }
    }
    pub(in crate::ui) fn has_reply_terminal(
        &self,
        session: Uuid,
        id: Uuid,
        cx: &gpui_kit::App,
    ) -> bool {
        self.terminal_panes
            .borrow()
            .get(&session)
            .is_some_and(|tabs| {
                tabs.entries.iter().any(|(_, p)| {
                    p.read(cx)
                        .reply
                        .as_ref()
                        .is_some_and(|r| r.reference.id == id)
                })
            })
    }
}

pub(in crate::ui) struct Status {
    pub label: String,
    pub ended: bool,
    pub failed: bool,
    pub password: bool,
    pub elapsed: Duration,
    pub tail: String,
}

impl TerminalPane {
    pub(in crate::ui) fn reply_ended(&self) -> bool {
        self.exited || self.reply.as_ref().is_none_or(|r| r.finished.is_some())
    }

    pub(in crate::ui) fn reply_status(&self) -> Option<Status> {
        let run = self.reply.as_ref()?;
        let ended = self.reply_ended();
        let output = if ended {
            String::new()
        } else {
            self.reply_output()
        };
        let password = !ended
            && self.process.password_input().unwrap_or_else(|| {
                let last = output
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim_end()
                    .to_lowercase();
                last.ends_with([':', '：'])
                    && ["password", "passphrase", "pass phrase", "密码", "口令"]
                        .iter()
                        .any(|p| last.contains(p))
            });
        let label = if ended {
            self.exit_code
                .map(|code| format!("退出码 {code}"))
                .unwrap_or_else(|| self.status.clone().unwrap_or_else(|| "已结束".into()))
        } else if password {
            String::from("等待输入密码")
        } else {
            "运行中".into()
        };
        let tail = output
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        Some(Status {
            label,
            ended,
            password,
            failed: ended && self.exit_code != Some(0),
            elapsed: run
                .finished
                .unwrap_or_else(std::time::Instant::now)
                .saturating_duration_since(run.started),
            tail,
        })
    }
    pub(in crate::ui) fn interrupt_reply(&mut self, cx: &mut Context<Self>) {
        if self.reply.is_some() && !self.exited {
            self.process.shutdown();
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, HarnessId, ReasoningLevel, Repository, TerminalReport, Uuid};
    #[cfg(unix)]
    use super::{Duration, Event, Process};
    use fastvibe_core::{AgentEvent, harness::RunState, repository::MessageRepository};

    #[test]
    fn command_language_controls_extraction_and_interpreter_identity() {
        for lang in ["CONSOLE", "shell-session", "shellsession"] {
            let command =
                Command::from_block(lang, "$ echo ok\r\nok\r\n  $ sample\r\n$   pwd").unwrap();
            assert!(command.transcript);
            assert_eq!(command.text.as_ref(), "echo ok\n  pwd");
            assert_eq!(
                command.key(),
                Command::from_block("shell", &command.text).unwrap().key()
            );
            assert!(
                !Command::from_block(lang, "example output")
                    .unwrap()
                    .runnable()
            );
        }
        let body = "  cd /\n\n\tpwd\n";
        for lang in ["sh", "BASH", "zsh", "shell"] {
            let cmd = Command::from_block(lang, body).unwrap();
            assert_eq!(cmd.text.as_ref(), body);
            assert!(!cmd.transcript);
            assert!(cmd.runnable());
        }
        assert_ne!(
            Command::from_block("sh", body).unwrap().key(),
            Command::from_block("bash", body).unwrap().key()
        );
        for lang in ["powershell", "ps1", "pwsh", "bat", "cmd"] {
            assert_eq!(Command::from_block(lang, body).is_some(), cfg!(windows));
        }
        for lang in ["", "text", "bash:example.sh", "rust", "shellscript"] {
            assert!(Command::from_block(lang, body).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn reply_pty_runs_only_prompt_lines_in_the_session_directory_and_drains_before_exit() {
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        let command = Command::from_block("console",
            "$ pwd\nexample /not/a/directory\n$ printf 'first\\n'\nexit 42\n$ printf 'last\\n'\n$ exit 7"
        ).unwrap();
        let (_process, rx) = Process::start(&cwd, command.program()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        let mut output = Vec::new();
        loop {
            assert!(std::time::Instant::now() < deadline, "command did not exit");
            match rx.try_recv() {
                Ok(Event::Output(bytes)) => output.extend(bytes),
                Ok(Event::Error(e) | Event::Exited(Err(e))) => panic!("{e}"),
                Ok(Event::Exited(Ok(status))) => {
                    assert_eq!(status, 7);
                    break;
                }
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(async_channel::TryRecvError::Closed) => panic!("missing exit event"),
            }
        }
        assert_eq!(
            String::from_utf8(output).unwrap().replace("\r\n", "\n"),
            format!("{}\nfirst\nlast\n", cwd.display())
        );
    }

    #[test]
    fn both_harnesses_replay_the_same_terminal_report_without_consuming_the_main_draft()
    -> anyhow::Result<()> {
        use fastvibe_core::{Role, attachment::ImportedAttachment, harness::model::ContentBlock};
        let repo = Repository::memory()?;
        let directory = std::env::temp_dir().canonicalize()?;
        let project = repo.add_project(directory.clone())?;
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let session = repo.create_session(project)?;
            repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
            let active = repo.prepare(session, "first")?;
            let note = ImportedAttachment::text("note", "in progress".into())?;
            repo.add_draft_attachments(session, std::slice::from_ref(&note))?;
            repo.draft(session, "still composing".into())?;
            let report = TerminalReport {
                terminal: Uuid::new_v4(),
                directory: directory.clone(),
                command: "echo 'quoted `shell`'\nprintf '%s' done".into(),
                output: "quoted `shell`\ndone".into(),
                status: "退出码 0".into(),
            };
            let item = repo.queue_text(session, &report.prompt())?;
            repo.apply(
                active.run_id,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )?;
            let delivery = repo.prepare_queued(session, item)?;
            assert_eq!(delivery.harness, harness);
            assert_eq!(
                TerminalReport::parse(
                    &delivery.request.prompt[delivery.request.history_prefix_len..]
                ),
                Some(report.clone())
            );
            repo.apply(
                delivery.run_id,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )?;
            let view = repo.session_view(session)?;
            let last = view.runs.last().unwrap();
            let msg = last
                .view
                .messages
                .iter()
                .find(|m| m.value.role == Role::User)
                .unwrap();
            let [ContentBlock::Text { text, .. }] = msg.value.blocks.as_slice() else {
                panic!("expected report text")
            };
            assert_eq!(TerminalReport::parse(text), Some(report.clone()));
            let row = fastvibe_app::presentation::DisplayRow::Message {
                run_id: last.run_id,
                parts: vec![fastvibe_app::presentation::MessagePart {
                    message: 0,
                    block: 0,
                }],
            };
            let index = fastvibe_app::presentation::outline::OutlineIndex::new(&view, &[row]);
            assert_eq!(index.entries[0].label, report.label());
            assert!(!index.entries[0].recallable);
            assert_eq!(index.search("quoted").matches.len(), 1);
            assert!(
                index
                    .search(&report.terminal.to_string())
                    .matches
                    .is_empty()
            );
            assert!(repo.prepare_queued(session, item).is_err());
            let stored = repo.session(session)?;
            assert_eq!(stored.draft, "still composing");
            assert_eq!(stored.draft_attachments, [note.attachment]);
            assert!(stored.queue.is_empty());
            assert!(TerminalReport::parse(&format!("example {}", report.prompt())).is_none());
            let (lead, _) = text.split_once("\n\n").unwrap();
            let mut extra = serde_json::to_value(report)?;
            extra["unexpected"] = true.into();
            assert!(TerminalReport::parse(&format!("{lead}\n\n{extra}")).is_none());
        }
        Ok(())
    }
}
