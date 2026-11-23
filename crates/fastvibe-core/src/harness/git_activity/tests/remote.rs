use super::*;
use crate::{
    harness::{HarnessId, RunState},
    repository::{MessageRepository, Repository},
};
use anyhow::{Result, ensure};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

fn git(path: &Path, args: &[&str]) -> Result<()> {
    let output = std::process::Command::new("git")
        .current_dir(path)
        .args(args)
        .output()?;
    ensure!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn checkout(directory: &Path) -> Result<tempfile::TempDir> {
    let remote = tempfile::tempdir()?;
    git(remote.path(), &["init", "--bare"])?;
    git(directory, &["init", "-b", "main"])?;
    git(directory, &["config", "user.name", "FastVibe fixture"])?;
    git(
        directory,
        &["config", "user.email", "fixture@example.invalid"],
    )?;
    git(directory, &["config", "core.hooksPath", "/dev/null"])?;
    git(directory, &["config", "commit.gpgsign", "false"])?;
    git(directory, &["commit", "--allow-empty", "-m", "Initial"])?;
    git(
        directory,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/demo.git",
        ],
    )?;
    git(
        directory,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            remote.path().to_str().unwrap(),
        ],
    )?;
    git(directory, &["push", "-u", "origin", "main"])?;
    Ok(remote)
}

struct Publisher;

impl Harness for Publisher {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }

    fn run(&self, req: AgentRequest) -> AgentRun {
        AgentRun::spawn(move |ctx| async move {
            let cwd = &req.working_directory;
            let mut tool = ToolView::new("push".into());
            tool.kind = ToolKind::Command;
            tool.status = ToolStatus::Running;
            ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(tool.clone()))))
                .await?;
            git(cwd, &["switch", "-c", "feature"])?;
            git(cwd, &["commit", "--allow-empty", "-m", "Publish change"])?;
            git(cwd, &["push", "-u", "origin", "feature"])?;
            tool.status = ToolStatus::Completed;
            tool.stdout = Some("Pushed feature. The server created a pull request.".into());
            ctx.emit(NormalizedEvent::root(Change::Tool(Box::new(tool))))
                .await?;
            Ok((RunState::Completed, None))
        })
    }
}

fn fake_github(directory: &Path) -> Result<PathBuf> {
    let fake = directory.join("gh-fixture");
    fs::write(
        &fake,
        r#"#!/bin/sh
set -eu
[ "$*" = 'pr view --json url,headRefName,createdAt' ]
[ "$GH_PROMPT_DISABLED" = "1" ]
touch .lookup-started
while [ ! -f .release-lookup ]; do sleep 0.01; done
created=$(date -u +%Y-%m-%dT%H:%M:%SZ)
printf '{"url":"https://github.com/example/demo/pull/71","headRefName":"feature","createdAt":"%s"}\n' "$created"
"#,
    )?;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700))?;
    Ok(fake)
}

#[test]
fn a_delayed_pull_request_attaches_to_the_original_push_without_reopening_it() -> Result<()> {
    for switch_branch in [false, true] {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        let _remote = checkout(root)?;
        let github = fake_github(root)?;
        let database = root.join("workspace.db");
        let repo = Repository::open(&database)?;
        let session = repo.create_session(repo.add_project(root.to_owned())?)?;
        let prepared = repo.prepare(session, "Publish a feature without printing its address")?;
        let origin = prepared.run_id;
        let observed = run(
            Arc::new(Publisher),
            prepared.request,
            Worktrees::default(),
            github.into_os_string(),
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(6), async {
                    loop {
                        let event = observed.events.recv().await?;
                        repo.apply(origin, &event)?;
                        if let AgentEvent::Finished { state, .. } = event {
                            assert_eq!(state, RunState::Completed);
                            break;
                        }
                    }
                    let before = repo.session_view(session)?;
                    assert_eq!(before.runs[0].view.state, Some(RunState::Completed));
                    assert!(
                        !before.runs[0]
                            .view
                            .git_events
                            .iter()
                            .any(|git| matches!(git.value, GitEvent::PullRequest { .. }))
                    );
                    assert!(
                        before.runs[0]
                            .view
                            .git_events
                            .iter()
                            .any(|git| matches!(git.value, GitEvent::Push { .. }))
                    );
                    let next = repo
                        .prepare(session, "Continue while lookup is pending")?
                        .run_id;
                    while !root.join(".lookup-started").is_file() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    if switch_branch {
                        git(root, &["switch", "main"])?;
                    }
                    fs::write(root.join(".release-lookup"), "")?;
                    let delayed = observed.events.recv().await;
                    if switch_branch {
                        assert!(delayed.is_err());
                    } else {
                        let event = delayed?;
                        assert!(matches!(&event, AgentEvent::Normalized(update)
                        if matches!(&update.change, Change::Git(GitEvent::PullRequest { url })
                            if url == "https://github.com/example/demo/pull/71")));
                        repo.apply(origin, &event)?;
                        repo.apply(origin, &event)?;
                    }
                    assert!(observed.events.recv().await.is_err());
                    assert_eq!(repo.session(session)?.state, RunState::Running);
                    repo.apply(
                        next,
                        &AgentEvent::Finished {
                            state: RunState::Completed,
                            error: None,
                        },
                    )?;
                    Ok::<_, anyhow::Error>(())
                })
                .await?
            })?;
        drop(repo);
        let reopened = Repository::open(&database)?;
        let view = reopened.session_view(session)?;
        let found = view
            .runs
            .iter()
            .flat_map(|r| &r.view.git_events)
            .filter(|record| matches!(record.value, GitEvent::PullRequest { .. }))
            .count();
        assert_eq!(found, usize::from(!switch_branch));
        assert!(view.runs[1].view.git_events.is_empty());
        assert_eq!(reopened.session_outputs(session)?.references.len(), found);
    }
    Ok(())
}
