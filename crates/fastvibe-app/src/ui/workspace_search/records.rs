use super::*;
use crate::ui::settings::SettingsSection;
use fastvibe_app::presentation::outline::{OutlineQuery, conversation_documents};
use fastvibe_core::{
    Project, Session,
    repository::{ArtifactFile, Routine, Snapshot},
};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn entries(snapshot: &Snapshot) -> Vec<Entry> {
    let projects: HashMap<_, _> = snapshot
        .projects
        .iter()
        .filter(|p| !p.archived)
        .map(|p| (p.id, p))
        .collect();
    let mut entries = Vec::new();
    for session in snapshot.sessions.iter().filter(|s| !s.archived) {
        if let Some(project) = projects.get(&session.project_id) {
            entries.push(session_entry(session, project));
        }
    }
    for project in snapshot
        .projects
        .iter()
        .filter(|p| !p.archived && !p.scratch)
    {
        let count = snapshot
            .sessions
            .iter()
            .filter(|s| s.project_id == project.id && !s.archived)
            .count();
        let mut entry = Entry::new(
            id("project", project.id),
            Destination::Project(project.id),
            &project.name,
            Mark::Icon("icons/hugeicons/folder.svg"),
        )
        .meta(project.path.display().to_string());
        entry.trail = format!("{count} 个会话");
        entries.push(entry);
    }
    for section in SettingsSection::ALL {
        entries.push(
            Entry::new(
                SharedString::from(format!("settings-{}", section as usize)),
                Destination::Section(section),
                section.label(),
                Mark::Icon(section.icon()),
            )
            .keywords("设置 settings"),
        );
    }
    let actions = [
        (
            "新建会话",
            Action::NewSession,
            "icons/hugeicons/message-square-plus.svg",
            "new session",
            Some("N"),
        ),
        (
            "打开项目…",
            Action::AddProject,
            "icons/hugeicons/folder-open.svg",
            "open add project",
            Some("O"),
        ),
        (
            "打开总览",
            Action::Page(WorkspacePage::Overview),
            "icons/hugeicons/dashboard.svg",
            "overview",
            None,
        ),
        (
            "打开用量",
            Action::Page(WorkspacePage::Usage),
            "icons/hugeicons/chart.svg",
            "usage tokens",
            None,
        ),
        (
            "打开作品",
            Action::Page(WorkspacePage::Artifacts),
            "icons/hugeicons/layers.svg",
            "artifacts",
            None,
        ),
        (
            "打开例程",
            Action::Page(WorkspacePage::Routines),
            "icons/hugeicons/clock.svg",
            "routines",
            None,
        ),
        (
            "打开市场",
            Action::Page(WorkspacePage::Marketplace),
            "icons/hugeicons/store.svg",
            "marketplace",
            None,
        ),
        (
            "打开设置",
            Action::Settings,
            "icons/hugeicons/settings.svg",
            "preferences settings",
            Some(","),
        ),
        (
            "显示快捷键",
            Action::Shortcuts,
            "icons/hugeicons/command.svg",
            "shortcuts keybindings",
            Some("/"),
        ),
        (
            "切换侧栏",
            Action::Sidebar,
            "icons/hugeicons/panel-left-open.svg",
            "toggle sidebar",
            Some("B"),
        ),
    ];
    for (label, action, icon, words, key) in actions {
        let mut entry =
            Entry::new(label, Destination::Action(action), label, Mark::Icon(icon)).keywords(words);
        if let Some(key) = key {
            entry.trail = format!(
                "{}{}",
                if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl+"
                },
                key
            );
        }
        entries.push(entry);
    }
    entries
}

fn id(prefix: &str, id: Uuid) -> SharedString {
    SharedString::from(format!("{prefix}-{id}"))
}

fn project_name(project: &Project) -> &str {
    if project.scratch {
        "无项目"
    } else {
        &project.name
    }
}

fn session_entry(session: &Session, project: &Project) -> Entry {
    let mut meta = project_name(project).to_owned();
    if let Some(checkout) = &session.checkout {
        meta.push_str(" · ");
        meta.push_str(&checkout.branch);
    }
    let mut entry = Entry::new(
        id("session", session.id),
        Destination::Session(session.id),
        &session.title,
        Mark::Harness(session.harness),
    )
    .meta(meta)
    .keywords(session.harness.label())
    .keywords(&session.working_directory.to_string_lossy());
    entry.at = session.updated_ms;
    entry.trail = relative_time(entry.at);
    entry
}

pub(super) fn catalog(path: &Path) -> anyhow::Result<Vec<Entry>> {
    let repo = Repository::open_reader(path)?;
    let snapshot = repo.snapshot()?;
    let projects: HashMap<_, _> = snapshot
        .projects
        .iter()
        .filter(|p| !p.archived)
        .map(|p| (p.id, p))
        .collect();
    let sessions: HashMap<_, _> = snapshot
        .sessions
        .iter()
        .filter(|s| !s.archived)
        .map(|s| (s.id, s))
        .collect();
    let mut entries = Vec::new();
    for ArtifactFile {
        session_id,
        project_id,
        path,
    } in repo.artifact_files()?
    {
        let Some(session) = sessions.get(&session_id) else {
            continue;
        };
        let Some(project) = projects.get(&project_id) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let mut entry = Entry::new(
            SharedString::from(format!("artifact-{project_id}-{path:?}")),
            Destination::Artifact(path.clone()),
            name,
            Mark::Icon("icons/hugeicons/file-code.svg"),
        )
        .meta(project_name(project))
        .keywords(&path.to_string_lossy());
        entry.at = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|duration| duration.as_millis().try_into().ok())
            .unwrap_or(session.updated_ms);
        entry.trail = relative_time(entry.at);
        entries.push(entry);
    }
    for Routine {
        id: routine_id,
        name,
        project_id,
        prompt,
        cadence,
        enabled,
        last_session,
        ..
    } in repo.routines()?
    {
        let Some(project) = projects.get(&project_id) else {
            continue;
        };
        let mut entry = Entry::new(
            id("routine", routine_id),
            Destination::Routine(routine_id),
            name,
            Mark::Icon("icons/hugeicons/clock.svg"),
        )
        .meta(format!("{} · {}", project_name(project), cadence.label()))
        .keywords(&prompt);
        entry.trail = if enabled { "已启用" } else { "已暂停" }.into();
        entry.at = last_session
            .and_then(|id| sessions.get(&id))
            .map_or(0, |s| s.updated_ms);
        entries.push(entry);
    }
    Ok(entries)
}

pub(super) fn index_conversations(
    repo: &Repository,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> anyhow::Result<()> {
    let pending = repo.pending_conversation_sources()?;
    let total = pending.len();
    let announce = total >= 5;
    if announce {
        progress(0, total);
    }
    let mut percentage = 0;
    for (index, source) in pending.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        if let Some(run) = repo.conversation_source(source)? {
            let documents = conversation_documents(source.session_id, run)?;
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            repo.index_conversation_source(source, &documents)?;
        }
        let complete = index + 1;
        if announce && complete * 100 / total > percentage {
            percentage = complete * 100 / total;
            progress(complete, total);
        }
    }
    Ok(())
}

pub(super) fn conversations(
    path: &Path,
    query: &OutlineQuery,
    cancelled: &AtomicBool,
    progress: impl FnMut(usize, usize),
) -> anyhow::Result<Vec<Entry>> {
    let repo = Repository::open_worker(path)?;
    index_conversations(&repo, cancelled, progress)?;
    if cancelled.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let snapshot = repo.snapshot()?;
    let projects: HashMap<_, _> = snapshot
        .projects
        .iter()
        .filter(|p| !p.archived)
        .map(|p| (p.id, p))
        .collect();
    let sessions: HashMap<_, _> = snapshot
        .sessions
        .iter()
        .filter(|s| !s.archived)
        .map(|s| (s.id, s))
        .collect();
    let mut entries = Vec::new();
    for hit in repo.search_conversations(query.words())? {
        let Some(session) = sessions.get(&hit.session_id) else {
            continue;
        };
        let Some(project) = projects.get(&session.project_id) else {
            continue;
        };
        let Some(snippet) = query.snippet(&hit.body) else {
            continue;
        };
        let mut entry = session_entry(session, project);
        entry.key = id("conversation", session.id);
        entry.destination = Destination::Conversation {
            session: session.id,
            anchor: serde_json::from_str(&hit.anchor)?,
            snippet,
        };
        if hit.count > 1 {
            entry.meta.push_str(&format!(" · {} 条匹配", hit.count));
        }
        entries.push(entry);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastvibe_core::harness::{AgentEvent, ContentKind, RunState};
    use fastvibe_core::repository::{MessageRepository as _, SessionEdit};

    #[::core::prelude::v1::test]
    fn searches_visible_transcripts_and_keeps_the_matching_message_location() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("search.db");
        let repository = Repository::open(&path)?;
        let project = repository.add_project(dir.path().to_path_buf())?;
        let visible = repository.create_session(project)?;
        let archived = repository.create_session(project)?;
        for session in [visible, archived] {
            let run = repository.prepare(session, "generic prompt")?.run_id;
            repository.apply(
                run,
                &AgentEvent::Content {
                    key: "reply".into(),
                    kind: ContentKind::Text,
                    text: "Café launch".into(),
                    append: false,
                    name: None,
                    state: RunState::Completed,
                },
            )?;
            repository.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )?;
        }
        repository.edit_sessions(&[archived], SessionEdit::Archive(true))?;
        let cancel = AtomicBool::new(false);
        let matches = conversations(&path, &OutlineQuery::new("cafe LAUNCH"), &cancel, |_, _| {})?;
        assert_eq!(matches.len(), 1);
        let Destination::Conversation {
            session,
            anchor,
            snippet,
        } = &matches[0].destination
        else {
            panic!("expected a conversation hit");
        };
        assert_eq!(*session, visible);
        assert_eq!(snippet, "Café launch");
        assert_eq!(anchor.run_id, repository.latest_run_id(visible)?.unwrap());
        assert!(repository.pending_conversation_sources()?.is_empty());
        let next = repository.prepare(visible, "Café launch again")?.run_id;
        repository.apply(
            next,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let pending = repository.pending_conversation_sources()?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].run_id, next);
        let next_results =
            conversations(&path, &OutlineQuery::new("CAFE launch"), &cancel, |_, _| {})?;
        assert_eq!(next_results.len(), 1);
        assert!(next_results[0].meta.ends_with("2 条匹配"));
        assert!(
            matches!(&next_results[0].destination, Destination::Conversation { anchor, .. } if anchor.run_id == next)
        );
        let fork = repository.fork_session_through(visible, next)?;
        let fork_run = repository.latest_run_id(fork)?.unwrap();
        let fork_results =
            conversations(&path, &OutlineQuery::new("Café launch"), &cancel, |_, _| {})?;
        assert_eq!(fork_results.len(), 2);
        assert!(fork_results.iter().any(|entry| matches!(&entry.destination,
            Destination::Conversation { session, anchor, .. } if *session == fork && anchor.run_id == fork_run)));
        cancel.store(true, Ordering::Relaxed);
        assert!(conversations(&path, &OutlineQuery::new("cafe"), &cancel, |_, _| {})?.is_empty());
        Ok(())
    }
}
