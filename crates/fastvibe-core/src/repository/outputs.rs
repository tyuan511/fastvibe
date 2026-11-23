//! Read a single chat's preview from the same normalized runs as its transcript.
use super::{
    workspace::{is_artifact, visit_run_files},
    *,
};
use crate::harness::model::{ContentBlock, GitEvent, PlanView, ViewState};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubReference {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub pull: bool,
}

impl GitHubReference {
    pub fn url(&self) -> String {
        format!(
            "https://github.com/{}/{}/{}/{}",
            self.owner,
            self.repo,
            if self.pull { "pull" } else { "issues" },
            self.number
        )
    }

    pub fn parse(href: &str) -> Option<Self> {
        let url = url::Url::parse(href).ok()?;
        if url.scheme() != "https"
            || !matches!(url.host_str(), Some("github.com" | "www.github.com"))
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let mut parts = url.path_segments()?;
        let owner = parts.next()?;
        let repo = parts.next()?;
        let pull = match parts.next()? {
            "pull" => true,
            "issues" => false,
            _ => return None,
        };
        let digits = parts.next()?;
        let login = owner.strip_suffix("[bot]").unwrap_or(owner);
        if !login.as_bytes().first()?.is_ascii_alphanumeric()
            || login.len() > 100
            || !login
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || repo.len() > 100
            || repo.starts_with('-')
            || matches!(repo, "" | "." | "..")
            || !repo
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
            || !digits.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let number = digits.parse().ok()?;
        (1..=9_007_199_254_740_991).contains(&number).then(|| Self {
            owner: owner.into(),
            repo: repo.into(),
            number,
            pull,
        })
    }
}

#[derive(Debug, Default)]
pub struct SessionPullRequests {
    pub opened: Vec<GitHubReference>,
    pub branch: Option<String>,
}

#[derive(Debug, Default)]
pub struct SessionOutputs {
    artifacts: Vec<PathBuf>,
    pub references: Vec<GitHubReference>,
    pub reply: Option<String>,
    pub turn_ms: Option<u64>,
    pub latest_started_ms: Option<u64>,
    pub latest_finished_ms: Option<u64>,
    pub checklist: Option<PlanView>,
    pub has_run: bool,
    pub waiting: usize,
}

impl Repository {
    /// Save a PR opened using the app without making up a chat turn for it.
    pub fn record_session_pull_request(&self, session: Uuid, url: &str) -> Result<()> {
        let reference = GitHubReference::parse(url)
            .filter(|reference| reference.pull)
            .context("Invalid GitHub pull request URL")?;
        self.db.execute(
            "INSERT INTO session_pull_requests(session_id,url,created_ms) VALUES(?1,?2,?3)
             ON CONFLICT(session_id,url) DO NOTHING",
            params![session.to_string(), reference.url(), now_ms() as i64],
        )?;
        Ok(())
    }

    pub fn session_pull_requests(
        &self,
        session: Uuid,
        directory: &Path,
    ) -> Result<SessionPullRequests> {
        let session = session.to_string();
        let mut statement = self.db.prepare_cached(
            "SELECT url FROM (
              SELECT url, created_ms AS at, rowid AS ordinal, 0 AS item
                FROM session_pull_requests WHERE session_id=?1
              UNION ALL
              SELECT e.value ->> '$.value.PullRequest.url', COALESCE(o.finished_ms,o.started_ms,0),
                     r.rowid, CAST(e.key AS INTEGER)
                FROM runs r JOIN view_runs v ON v.run_id=r.id
                LEFT JOIN run_origins o ON o.run_id=r.id, json_each(v.payload,'$.git_events') e
                WHERE r.session_id=?1 AND json_type(e.value,'$.value.PullRequest.url')='text'
             ) ORDER BY at DESC, ordinal DESC, item DESC",
        )?;
        let mut opened = Vec::new();
        let mut seen = HashSet::new();
        for url in statement.query_map([&session], |row| row.get::<_, String>(0))? {
            if let Some(reference) =
                GitHubReference::parse(&url?).filter(|reference| reference.pull)
                && seen.insert(reference.url().to_ascii_lowercase())
            {
                opened.push(reference);
            }
        }
        let branch = self.db.prepare_cached(
            "SELECT e.value ->> '$.value.Branch.branch'
             FROM runs r JOIN view_runs v ON v.run_id=r.id JOIN run_origins o ON o.run_id=r.id,
                  json_each(v.payload,'$.git_events') e
             WHERE r.session_id=?1 AND o.directory=?2 AND json_type(e.value,'$.value.Branch.branch')='text'
             ORDER BY r.rowid DESC, CAST(e.key AS INTEGER) DESC LIMIT 1",
        )?.query_row(params![session, directory.to_string_lossy()], |row| row.get(0)).optional()?;
        Ok(SessionPullRequests { opened, branch })
    }

    pub(super) fn has_recorded_push(&self, run: Uuid) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM view_runs v, json_each(v.payload, '$.git_events') AS e
               WHERE v.run_id=? AND json_type(e.value, '$.value.Push') IS NOT NULL)",
            [run.to_string()],
            |r| r.get(0),
        )?)
    }

    pub(super) fn has_reported_pull_request(&self, session: Uuid, url: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN view_runs v ON v.run_id=r.id,
                            json_each(v.payload, '$.git_events') AS e
               WHERE r.session_id=?1 AND e.value ->> '$.value.PullRequest.url' = ?2 COLLATE NOCASE)",
            params![session.to_string(), url], |r| r.get(0),
        )?)
    }

    pub fn session_outputs(&self, session: Uuid) -> Result<SessionOutputs> {
        // A single SELECT gives the entire card a consistent read snapshot. Include copied runs
        // in a fork and resolve relative paths against their original turn's working directory.
        let mut statement = self.db.prepare(
            "SELECT v.payload, COALESCE(o.directory, json_extract(s.payload, '$.working_directory')),
                    o.started_ms, o.finished_ms
             FROM runs r JOIN sessions s ON s.id=r.session_id JOIN view_runs v ON v.run_id=r.id
             LEFT JOIN run_origins o ON o.run_id=r.id WHERE r.session_id=? ORDER BY r.rowid DESC"
        )?;
        let mut rows = statement.query([session.to_string()])?;
        let mut outputs = SessionOutputs::default();
        let mut files = HashSet::new();
        let mut refs = HashSet::new();
        while let Some(row) = rows.next()? {
            let view: ViewState = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
            let directory = Path::new(row.get_ref(1)?.as_str()?);
            if !outputs.has_run {
                outputs.latest_started_ms = row
                    .get::<_, Option<i64>>(2)?
                    .and_then(|ms| ms.try_into().ok());
                outputs.latest_finished_ms = row
                    .get::<_, Option<i64>>(3)?
                    .and_then(|ms| ms.try_into().ok());
                outputs.has_run = true;
            }
            if outputs.checklist.is_none() {
                outputs.checklist = view.latest_checklist().cloned();
            }
            outputs.waiting += view
                .interactions
                .iter()
                .filter(|i| i.value.waits_for_user())
                .count();
            if outputs.turn_ms.is_none()
                && let (Some(start), Some(end)) =
                    (row.get::<_, Option<i64>>(2)?, row.get::<_, Option<i64>>(3)?)
            {
                outputs.turn_ms = end.checked_sub(start).and_then(|ms| ms.try_into().ok());
            }
            let mut candidates = Vec::new();
            visit_run_files(&view, directory, |path, deleted| {
                if is_artifact(&path) {
                    candidates.push((path, deleted));
                }
            });
            for (path, deleted) in candidates.into_iter().rev() {
                if files.insert(path.clone()) && !deleted {
                    outputs.artifacts.push(path);
                }
            }
            if outputs.reply.is_none() || outputs.references.len() < 50 {
                for item in view.git_events.iter().rev() {
                    if outputs.references.len() == 50 {
                        break;
                    }
                    if let GitEvent::PullRequest { url } = &item.value
                        && let Some(reference) = GitHubReference::parse(url)
                        && refs.insert((
                            reference.owner.to_ascii_lowercase(),
                            reference.repo.to_ascii_lowercase(),
                            reference.number,
                        ))
                    {
                        outputs.references.push(reference);
                    }
                }
                outputs.collect_replies(&view, &mut refs);
            }
        }
        Ok(outputs)
    }
}

impl SessionOutputs {
    /// Read current filesystem state on the preview worker, including after a cached chat reopens.
    pub fn live_artifacts(&self) -> impl Iterator<Item = &PathBuf> {
        self.artifacts.iter().filter(|path| path.is_file())
    }

    fn collect_replies(&mut self, view: &ViewState, seen: &mut HashSet<(String, String, u64)>) {
        let mut end = view.messages.len();
        while end > 0 && (self.reply.is_none() || self.references.len() < 50) {
            let last = &view.messages[end - 1];
            let mut start = end - 1;
            if last.value.role == Role::Assistant
                && last.scope.is_root(view.remote_session_id.as_deref())
            {
                // Claude can stream the text blocks of one native message as separate entries.
                while start > 0 && last.scope.message_id.is_some() {
                    let prev = &view.messages[start - 1];
                    if prev.value.role != Role::Assistant
                        || prev.scope.message_id != last.scope.message_id
                        || !last.scope.same_owner(&prev.scope)
                    {
                        break;
                    }
                    start -= 1;
                }
                let markdown: String = view.messages[start..end]
                    .iter()
                    .flat_map(|m| &m.value.blocks)
                    .filter_map(|b| match b {
                        ContentBlock::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                if self.reply.is_none() {
                    let text = plain_excerpt(&markdown);
                    if !text.is_empty() {
                        self.reply = Some(text);
                    }
                }
                if self.references.len() < 50 {
                    for reference in github_references(&markdown) {
                        if self.references.len() == 50 {
                            break;
                        }
                        if seen.insert((
                            reference.owner.to_ascii_lowercase(),
                            reference.repo.to_ascii_lowercase(),
                            reference.number,
                        )) {
                            self.references.push(reference);
                        }
                    }
                }
            }
            end = start;
        }
    }
}

/// Match the addresses emitted in prose, Markdown destinations or code examples. Stop at
/// non-URL punctuation (including CJK punctuation) before validating the host and path.
pub(crate) fn github_references(markdown: &str) -> impl Iterator<Item = GitHubReference> + '_ {
    markdown
        .rmatch_indices("https://")
        .filter_map(|(start, _)| {
            let href = &markdown[start..];
            let end = href
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_-./?#=&%~+:@!$*,;".contains(c)))
                .unwrap_or(href.len());
            GitHubReference::parse(href[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']))
        })
}

fn plain_excerpt(markdown: &str) -> String {
    let mut plain = String::new();
    let mut count = 0;
    let mut space = false;
    let mut in_code = false;
    for event in Parser::new_ext(markdown, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                space = true;
            }
            _ if in_code => (),
            Event::Text(text) | Event::Code(text) => {
                for c in text.chars() {
                    if c.is_whitespace() {
                        space = true;
                    } else {
                        if space && !plain.is_empty() {
                            if count + 1 >= 600 {
                                return plain;
                            }
                            plain.push(' ');
                            count += 1;
                        }
                        plain.push(c);
                        count += 1;
                        if count == 600 {
                            return plain;
                        }
                        space = false;
                    }
                }
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_)) => space = true,
            _ => (),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::model::*;

    #[test]
    fn sidebar_receipts_merge_native_and_run_prs_by_session() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let db = Repository::memory()?;
        let project = db.add_project(folder.path().to_owned())?;
        let session = db.create_session(project)?;
        let other = db.create_session(project)?;
        let directory = db.session(session)?.working_directory;
        let run = db
            .prepare(session, "review https://github.com/team/repo/pull/99")?
            .run_id;
        for event in [
            GitEvent::Branch {
                branch: "feature/earlier".into(),
            },
            GitEvent::Branch {
                branch: "feature/final".into(),
            },
            GitEvent::PullRequest {
                url: "https://github.com/team/repo/pull/2".into(),
            },
            GitEvent::PullRequest {
                url: "https://github.com/Outside/other/pull/3".into(),
            },
        ] {
            db.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope: Scope::default(),
                    change: Change::Git(event),
                })),
            )?;
        }
        db.record_session_pull_request(session, "https://www.github.com/TEAM/Repo/pull/2/files")?;
        db.record_session_pull_request(session, "https://github.com/team/repo/pull/7")?;
        db.record_session_pull_request(session, "https://github.com/Team/Repo/pull/7")?;
        assert!(
            db.record_session_pull_request(session, "https://github.com/team/repo/issues/4")
                .is_err()
        );
        let result = db.session_pull_requests(session, &directory)?;
        assert_eq!(result.branch.as_deref(), Some("feature/final"));
        let mut ids = result
            .opened
            .iter()
            .map(|reference| reference.number)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, [2, 3, 7]);
        assert!(
            db.session_pull_requests(session, &folder.path().join("another"))?
                .branch
                .is_none()
        );
        assert!(
            db.session_pull_requests(other, folder.path())?
                .opened
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn preview_reads_its_own_chat_across_forks_and_selection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Repository::memory()?;
        let project = db.add_project(root.path().to_owned())?;
        let chat = db.create_session(project)?;
        let run = db
            .prepare(chat, "ignore https://github.com/unrelated/repo/issues/71")?
            .run_id;
        db.apply(run, &AgentEvent::SessionReady("thread".into()))?;
        let send = |id: &str, scope: Scope, role, blocks| {
            db.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope,
                    change: Change::Message(MessageView {
                        id: id.into(),
                        phase: None,
                        role,
                        blocks,
                        state: RunState::Completed,
                        final_: true,
                    }),
                })),
            )
        };
        let root_scope = Scope {
            session_id: Some("thread".into()),
            agent_id: Some("thread".into()),
            message_id: Some("answer".into()),
            ..Default::default()
        };
        send(
            "first",
            root_scope.clone(),
            Role::Assistant,
            vec![ContentBlock::text("**已完")],
        )?;
        send(
            "second",
            root_scope.clone(),
            Role::Assistant,
            vec![
                ContentBlock::text(
                    "成** [迁移](https://www.github.com/Owner/Repo/pull/3/files)。\n\n",
                ),
                ContentBlock::Thinking {
                    text: "内部记录".into(),
                    signature: None,
                },
                ContentBlock::text("保留 KIND_LOOK。\n\n```sh\n不要预览\n```"),
            ],
        )?;
        send(
            "child",
            Scope {
                parent_tool_use_id: Some("worker".into()),
                ..root_scope.clone()
            },
            Role::Assistant,
            vec![ContentBlock::text(
                "不同任务 https://github.com/other/repo/issues/3",
            )],
        )?;
        send(
            "tool",
            root_scope,
            Role::Tool,
            vec![ContentBlock::text("命令输出")],
        )?;
        db.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let fork = db.fork_session_through(chat, run)?;
        let other = db.create_session(project)?;
        assert!(!db.session_outputs(other)?.has_run);
        let original = db.session_outputs(chat)?;
        for id in [chat, fork] {
            let got = db.session_outputs(id)?;
            assert!(got.latest_started_ms.is_some() && got.latest_finished_ms.is_some());
            assert_eq!(got.latest_started_ms, original.latest_started_ms);
            assert_eq!(got.latest_finished_ms, original.latest_finished_ms);
            assert_eq!(got.reply.as_deref(), Some("已完成 迁移。 保留 KIND_LOOK。"));
            assert_eq!(got.references.len(), 1);
            assert!(got.references[0].pull);
            assert_eq!(got.references[0].owner, "Owner");
            assert!(got.has_run && got.turn_ms.is_some());
        }
        db.prepare(fork, "continue")?;
        let active = db.session_outputs(fork)?;
        assert!(active.latest_started_ms.is_some());
        assert_eq!(
            active.latest_finished_ms, None,
            "the previous turn's end cannot close the live bar"
        );
        Ok(())
    }

    #[test]
    fn artifacts_use_the_original_directory_and_are_rechecked_after_a_cached_read() -> Result<()> {
        let root = tempfile::tempdir()?;
        let repo = Repository::memory()?;
        let project = repo.add_project(root.path().to_owned())?;
        let chat = repo.create_session(project)?;
        let first = repo.prepare(chat, "create")?.run_id;
        let diff = |run, files: Vec<(&str, FileChangeKind)>| {
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Diff {
                    id: "diff".into(),
                    diff: String::new(),
                    files: files
                        .into_iter()
                        .map(|(name, kind)| FileChange {
                            path: name.into(),
                            old_path: None,
                            kind,
                            diff: None,
                            before: None,
                            after: None,
                        })
                        .collect(),
                }))),
            )
        };
        diff(
            first,
            vec![
                ("old.md", FileChangeKind::Add),
                ("keep.md", FileChangeKind::Add),
            ],
        )?;
        let finish = |run| {
            repo.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
        };
        finish(first)?;
        let second = repo.prepare(chat, "change")?.run_id;
        diff(
            second,
            vec![
                ("old.md", FileChangeKind::Delete),
                ("new.md", FileChangeKind::Add),
            ],
        )?;
        finish(second)?;
        let fork = repo.fork_session_through(chat, second)?;
        let folder = root.path().join("elsewhere");
        std::fs::create_dir(&folder)?;
        repo.set_working_directory(fork, &folder)?;
        for name in ["old.md", "keep.md", "new.md"] {
            std::fs::write(root.path().join(name), "test")?;
        }
        let outputs = repo.session_outputs(fork)?;
        let names = || {
            outputs
                .live_artifacts()
                .map(|p| p.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(), ["new.md", "keep.md"]);
        std::fs::remove_file(root.path().join("new.md"))?;
        assert_eq!(names(), ["keep.md"]);
        Ok(())
    }

    #[test]
    fn preview_limits_unicode_text_and_deduplicates_recent_references_by_repository() {
        assert_eq!(plain_excerpt(&"界".repeat(601)), "界".repeat(600));
        let markdown = "https://github.com/old/R/issues/3 https://github.com/A/B/pull/5/files。\nhttps://www.github.com/a/b/issues/5#note https://github.com.evil/other/R/pull/1 https://user@github.com/no/no/pull/3 https://github.com:9000/A/R/issues/3 https://github.com/A/-repo/pull/1 https://github.com/A/B/issues/0 https://github.com/A/B/pull/1x";
        let mut view = ViewState::default();
        view.apply(&NormalizedEvent::root(Change::Message(MessageView {
            id: "reply".into(),
            phase: None,
            role: Role::Assistant,
            blocks: vec![ContentBlock::text(markdown)],
            state: RunState::Completed,
            final_: true,
        })));
        let mut outputs = SessionOutputs::default();
        outputs.collect_replies(&view, &mut HashSet::new());
        let refs: Vec<_> = outputs
            .references
            .iter()
            .map(|r| (r.owner.as_str(), r.number))
            .collect();
        assert_eq!(refs, [("a", 5), ("old", 3)]);
    }
}
