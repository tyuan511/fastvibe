use anyhow::{Context as _, Result};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

pub(super) enum Event {
    Output(Vec<u8>),
    Error(String),
    Exited(std::result::Result<u32, String>),
}

pub(super) struct Process {
    master: Box<dyn MasterPty + Send>,
    input: mpsc::Sender<Vec<u8>>,
    stop: mpsc::Sender<Option<i32>>,
}

impl Process {
    pub(super) fn start(
        cwd: &Path,
        mut command: CommandBuilder,
    ) -> Result<(Self, async_channel::Receiver<Event>)> {
        anyhow::ensure!(cwd.is_dir(), "工作目录不存在");
        command.cwd(cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        let pair = native_pty_system()
            .openpty(PtySize::default())
            .context("创建终端失败")?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(command).context("启动终端失败")?;
        drop(pair.slave);

        let (events, receiver) = async_channel::bounded(32);
        let output = events.clone();
        let (drained, reader_done) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = [0; 8192];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        if output
                            .send_blocking(Event::Output(bytes[..count].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break, // Unix PTYs may report EIO when the last slave closes.
                }
            }
            let _ = drained.send(());
        });
        let (input, commands) = mpsc::channel::<Vec<u8>>();
        let errors = events.clone();
        thread::spawn(move || {
            for bytes in commands {
                if let Err(error) = writer.write_all(&bytes).and_then(|_| writer.flush()) {
                    let _ = errors.send_blocking(Event::Error(error.to_string()));
                    break;
                }
            }
        });
        let (stop, shutdown) = mpsc::channel::<Option<i32>>();
        thread::spawn(move || {
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Ok(status),
                    Err(error) => break Err(error),
                    Ok(None) => {}
                }
                match shutdown.recv_timeout(Duration::from_millis(100)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    close => {
                        // Interactive shells put foreground jobs in a separate process group.
                        #[cfg(unix)]
                        if let (Ok(Some(group)), Some(child_id)) = (close, child.process_id()) {
                            use nix::{
                                sys::signal::{Signal, killpg},
                                unistd::{Pid, getsid},
                            };
                            let group = Pid::from_raw(group);
                            if group.as_raw() > 1
                                && getsid(Some(group))
                                    .is_ok_and(|sid| sid.as_raw() as u32 == child_id)
                            {
                                let _ = killpg(group, Signal::SIGHUP);
                                if group.as_raw() as u32 != child_id {
                                    let _ = killpg(group, Signal::SIGKILL);
                                }
                            }
                        }
                        #[cfg(not(unix))]
                        let _ = close;
                        let _ = child.kill();
                        break child.wait();
                    }
                }
            };
            // The process and the PTY reader finish independently. Let queued output
            // precede the exit report, also when a descendant holds the slave open.
            let _ = reader_done.recv_timeout(Duration::from_millis(300));
            let result = status
                .map(|s| s.exit_code())
                .map_err(|e| format!("终端进程错误 · {e}"));
            let _ = events.send_blocking(Event::Exited(result));
        });
        Ok((
            Self {
                master: pair.master,
                input,
                stop,
            },
            receiver,
        ))
    }

    pub(super) fn password_input(&self) -> Option<bool> {
        #[cfg(unix)]
        {
            use nix::sys::termios::LocalFlags;
            self.master.get_termios().map(|m| {
                !m.local_flags.contains(LocalFlags::ECHO)
                    && m.local_flags.contains(LocalFlags::ICANON)
            })
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
    pub(super) fn send(&self, bytes: Vec<u8>) -> bool {
        self.input.send(bytes).is_ok()
    }

    pub(super) fn resize(&self, rows: u16, cols: u16) -> Result<()> {
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
    }
}

impl Process {
    pub(super) fn shutdown(&self) {
        #[cfg(unix)]
        let group = self.master.process_group_leader();
        #[cfg(not(unix))]
        let group = None;
        let _ = self.stop.send(group);
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn session_pty_survives_its_originating_pane_resizes_and_reaps_on_close() {
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env("EXPECTED_CWD", cwd.as_os_str());
        cmd.args([
            "-c",
            r#"test -t 0 && test "$PWD" = "$EXPECTED_CWD" || exit 10
printf 'ready\n'
IFS= read -r line || exit 11
test "$line" = "fixed" && printf 'confirmed\n'
IFS= read -r hold"#,
        ]);
        let (process, rx) = Process::start(&cwd, cmd).unwrap();
        process.resize(17, 53).unwrap();
        let win = process.master.get_size().unwrap();
        assert_eq!((win.rows, win.cols), (17, 53));
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut output = String::new();
        let session = uuid::Uuid::new_v4();
        let host = super::super::SessionTerminals::<super::super::TerminalTabs<Process>>::default();
        let originating_pane = host.clone();
        originating_pane
            .borrow_mut()
            .entry(session)
            .or_default()
            .push(process);
        drop(originating_pane);
        let reopened_pane = host.clone();
        // Opening and closing a second shell must leave a foreground job in the
        // original PTY ready to receive input even after its pane was detached.
        let mut second = CommandBuilder::new("/bin/sh");
        second.args(["-c", "read -r line"]);
        let (sibling, _sibling_output) = Process::start(&cwd, second).unwrap();
        {
            let mut all = reopened_pane.borrow_mut();
            let tabs = all.get_mut(&session).unwrap();
            tabs.push(sibling);
            assert_eq!(tabs.entries.len(), 2);
            drop(tabs.close());
        }
        let mut sent = false;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(Event::Output(bytes)) => {
                    output.push_str(&String::from_utf8_lossy(&bytes));
                    if !sent && output.contains("ready") {
                        assert!(
                            reopened_pane.borrow()[&session]
                                .active()
                                .unwrap()
                                .send(b"fixed\r".to_vec())
                        );
                        sent = true;
                    }
                    if output.contains("confirmed") {
                        reopened_pane.borrow_mut().remove(&session);
                    }
                }
                Ok(Event::Exited(_)) => {
                    assert!(!host.borrow().contains_key(&session), "{output:?}");
                    return;
                }
                Ok(Event::Error(e)) => panic!("{e}"),
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("fixture did not exit: {output:?}");
    }
}
