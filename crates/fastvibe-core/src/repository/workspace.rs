//! Workspace-wide projections used by the overview, usage and artifact library.
use super::*;
use crate::harness::model::{
    ContentBlock, FileChange, FileChangeKind, ResourceSource, Scoped, TokenUsage, UsageScope,
    UsageView, ViewState,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct UsageSample {
    pub run_id: Uuid,
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub model: String,
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct ArtifactFile {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub path: PathBuf,
}

fn count(tokens: &TokenUsage, message_usage: bool) -> Option<u64> {
    tokens.total.or_else(|| {
        if tokens.input.is_none()
            && tokens.output.is_none()
            && !(message_usage && (tokens.cache_read.is_some() || tokens.cache_write.is_some()))
        {
            return None;
        }
        let cache = if message_usage {
            tokens
                .cache_read
                .unwrap_or(0)
                .saturating_add(tokens.cache_write.unwrap_or(0))
        } else {
            0
        };
        Some(
            tokens
                .input
                .unwrap_or(0)
                .saturating_add(tokens.output.unwrap_or(0))
                .saturating_add(cache),
        )
    })
}

/// Totals observed across the displayed session, including its copied history in a fork.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReportedUsage {
    pub tokens: TokenUsage,
    pub cost_usd: Option<f64>,
}

fn add_count(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        _ => a.or(b),
    }
}

fn combine(
    a: &TokenUsage,
    b: &TokenUsage,
    op: fn(Option<u64>, Option<u64>) -> Option<u64>,
) -> TokenUsage {
    TokenUsage {
        total: op(a.total, b.total),
        input: op(a.input, b.input),
        output: op(a.output, b.output),
        reasoning: op(a.reasoning, b.reasoning),
        cache_read: op(a.cache_read, b.cache_read),
        cache_write: op(a.cache_write, b.cache_write),
    }
}

#[derive(Default)]
struct UsageLedger {
    cumulative: HashMap<(String, String), TokenUsage>,
}

impl UsageLedger {
    fn record<'a>(
        &mut self,
        session: &str,
        driver: &str,
        remote: Option<&str>,
        values: &'a [Scoped<UsageView>],
    ) -> (ReportedUsage, Option<&'a str>) {
        let root = || {
            values
                .iter()
                .filter(|u| u.scope.is_root(remote) && u.value.is_model_usage(driver))
        };
        let scoped = |scope| root().find(|u| u.value.scope == scope);
        let claude = driver == HarnessId::ClaudeCode.key();
        let counted = |u: &UsageView| TokenUsage {
            total: count(&u.tokens, claude),
            ..u.tokens.clone()
        };
        let turn = scoped(UsageScope::Turn);
        let delta = scoped(UsageScope::Session).and_then(|u| {
            let total = count(&u.value.tokens, false)?;
            let current = TokenUsage {
                total: Some(total),
                ..u.value.tokens.clone()
            };
            let owner = remote.or(u.scope.session_id.as_deref()).unwrap_or(session);
            let previous = self
                .cumulative
                .entry((driver.to_owned(), owner.to_owned()))
                .or_default();
            let reset = previous.total.is_some_and(|n| n > total);
            let result = if reset {
                current.clone()
            } else {
                combine(previous, &current, |old, new| {
                    new.map(|n| n.checked_sub(old.unwrap_or(0)).unwrap_or(n))
                })
            };
            // Reports can omit individual counters between two populated snapshots.
            *previous = if reset {
                current
            } else {
                combine(previous, &current, |a, b| b.or(a))
            };
            Some(result)
        });
        let messages = || root().filter(|u| u.value.scope == UsageScope::Message);
        let tokens = turn
            .map(|u| counted(&u.value))
            .filter(|t| t.total.is_some())
            .or(delta)
            .unwrap_or_else(|| {
                messages().fold(TokenUsage::default(), |sum, u| {
                    combine(&sum, &counted(&u.value), add_count)
                })
            });
        let cost_usd = turn.and_then(|u| u.value.cost_usd).or_else(|| {
            root()
                .filter(|u| u.value.scope == UsageScope::Model)
                .filter_map(|u| u.value.cost_usd)
                .reduce(|a, b| a + b)
        });
        (
            ReportedUsage { tokens, cost_usd },
            messages()
                .next_back()
                .and_then(|u| u.value.model.as_deref()),
        )
    }
}

impl SessionView {
    pub fn reported_usage(&self) -> ReportedUsage {
        let session = self.cursor.session_id.to_string();
        let mut ledger = UsageLedger::default();
        let mut sum = ReportedUsage::default();
        for run in &self.runs {
            let (sample, _) = ledger.record(
                &session,
                run.harness.key(),
                run.view.remote_session_id.as_deref(),
                &run.view.usage,
            );
            sum.tokens = combine(&sum.tokens, &sample.tokens, add_count);
            if let Some(cost) = sample.cost_usd {
                *sum.cost_usd.get_or_insert(0.) += cost;
            }
        }
        sum
    }
}

impl Repository {
    /// Work from run snapshots so intermediate streaming usage and forked
    /// transcripts do not charge the same tokens twice.
    pub fn workspace_usage(&self) -> Result<Vec<UsageSample>> {
        let mut statement = self.db.prepare(
            "SELECT r.session_id,s.project_id,r.model,r.harness,o.started_ms,
                    json_extract(v.payload,'$.remote_session_id'),json_extract(v.payload,'$.usage'),
                    json_extract(v.payload,'$.model'),o.finished_ms,r.id
             FROM workspace_runs r JOIN sessions s ON s.id=r.session_id JOIN view_runs v ON v.run_id=r.id
             LEFT JOIN run_origins o ON o.run_id=r.id
             ORDER BY COALESCE(o.started_ms,0),r.ordinal")?;
        let mut rows = statement.query([])?;
        let mut ledger = UsageLedger::default();
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let session: String = row.get(0)?;
            let driver: String = row.get(3)?;
            let remote: Option<String> = row.get(5)?;
            let values: Vec<Scoped<UsageView>> = serde_json::from_str(&row.get::<_, String>(6)?)?;
            let (sample, model) = ledger.record(&session, &driver, remote.as_deref(), &values);
            result.push(UsageSample {
                run_id: row.get::<_, String>(9)?.parse()?,
                session_id: session.parse()?,
                project_id: row.get::<_, String>(1)?.parse()?,
                model: row
                    .get::<_, Option<String>>(7)?
                    .or_else(|| model.map(str::to_owned))
                    .unwrap_or(row.get(2)?),
                finished_ms: row
                    .get::<_, Option<i64>>(8)?
                    .and_then(|n| n.try_into().ok()),
                started_ms: row
                    .get::<_, Option<i64>>(4)?
                    .and_then(|n| n.try_into().ok()),
                tokens: sample.tokens.total,
                cost_usd: sample.cost_usd,
            });
        }
        Ok(result)
    }

    /// Files explicitly returned by a tool or assistant, plus generated
    /// document/media paths reported in actual file changes.
    pub fn artifact_files(&self) -> Result<Vec<ArtifactFile>> {
        let mut q=self.db.prepare("SELECT r.session_id,s.project_id,COALESCE(d.directory,json_extract(s.payload,'$.working_directory')),v.payload
            FROM workspace_runs r JOIN sessions s ON s.id=r.session_id JOIN view_runs v ON v.run_id=r.id
            LEFT JOIN run_origins d ON d.run_id=r.id ORDER BY r.ordinal DESC")?;
        let mut rows = q.query([])?;
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        while let Some(row) = rows.next()? {
            let session_id = row.get::<_, String>(0)?.parse()?;
            let project_id = row.get::<_, String>(1)?.parse()?;
            let cwd = PathBuf::from(row.get::<_, String>(2)?);
            let view: ViewState = serde_json::from_str(&row.get::<_, String>(3)?)?;
            visit_run_files(&view, &cwd, |path, deleted| {
                if !deleted && is_artifact(&path) && seen.insert((project_id, path.clone())) {
                    files.push(ArtifactFile {
                        session_id,
                        project_id,
                        path,
                    });
                }
            });
        }
        Ok(files)
    }
}

pub(super) fn visit_run_files(view: &ViewState, cwd: &Path, mut push: impl FnMut(PathBuf, bool)) {
    for message in view
        .messages
        .iter()
        .filter(|m| m.value.role == Role::Assistant)
    {
        output_paths(&message.value.blocks, &mut |s| push(cwd.join(s), false));
    }
    for tool in &view.tools {
        let base = tool
            .value
            .cwd
            .as_deref()
            .map(|path| cwd.join(path))
            .unwrap_or_else(|| cwd.to_owned());
        output_paths(&tool.value.output, &mut |s| push(base.join(s), false));
        if tool.value.status == crate::harness::ToolStatus::Completed {
            visit_changes(&base, &tool.value.files, &mut push);
        }
    }
    for task in &view.tasks {
        if let Some(path) = task.value.output_file.as_deref() {
            push(cwd.join(path), false)
        }
    }
    for diff in &view.diffs {
        visit_changes(cwd, &diff.value.files, &mut push);
    }
}

fn visit_changes(base: &Path, files: &[FileChange], push: &mut impl FnMut(PathBuf, bool)) {
    for file in files {
        if file.kind == FileChangeKind::Move
            && let Some(old) = &file.old_path
        {
            push(base.join(old), true);
        }
        push(base.join(&file.path), file.kind == FileChangeKind::Delete);
    }
}

fn output_paths(blocks: &[ContentBlock], push: &mut impl FnMut(&str)) {
    for block in blocks {
        if let ContentBlock::File(resource)
        | ContentBlock::Image(resource)
        | ContentBlock::Audio(resource) = block
        {
            match &resource.source {
                ResourceSource::Path(path) => push(path),
                ResourceSource::Content(items) => output_paths(items, push),
                _ => {}
            }
        }
    }
}

pub(super) fn is_artifact(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "html"
            | "htm"
            | "pdf"
            | "docx"
            | "pptx"
            | "xlsx"
            | "md"
            | "csv"
            | "png"
            | "svg"
            | "webp"
            | "gif"
            | "jpeg"
            | "jpg"
            | "mp4"
            | "mov"
            | "wav"
            | "mp3"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::model::*;
    fn usage(scope: UsageScope, id: &str, tokens: TokenUsage, cost: Option<f64>) -> Change {
        Change::Usage(UsageView {
            id: id.into(),
            scope,
            model: None,
            tokens,
            cost_usd: cost,
            context_window: None,
            max_output_tokens: None,
            duration_ms: None,
        })
    }
    fn write(repo: &Repository, run: Uuid, scope: Scope, change: Change) -> Result<()> {
        repo.apply(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent { scope, change })),
        )
    }
    fn finish(repo: &Repository, run: Uuid) -> Result<()> {
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
    }

    #[test]
    fn background_reader_never_recovers_live_runs() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let db = folder.path().join("workspace.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(folder.path().to_owned())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "test")?.run_id;
        let reader = Repository::open_reader(db)?;
        assert_eq!(reader.workspace_usage()?[0].run_id, run);
        assert_eq!(repo.session(chat)?.state, RunState::Running);
        assert!(reader.set_preference_value("readonly", &true).is_err());
        finish(&repo, run)?;
        assert!(reader.workspace_usage()?[0].finished_ms.is_some());
        Ok(())
    }

    #[test]
    fn usage_tracks_resumed_sessions_and_counts_each_original_turn_once() -> Result<()> {
        let repo = Repository::memory()?;
        let p = repo.add_project(std::env::temp_dir())?;
        let s = repo.create_session(p)?;
        let scope = Scope {
            session_id: Some("remote".into()),
            agent_id: Some("remote".into()),
            ..Default::default()
        };
        let mut last = None;
        for total in [100, 240] {
            let run = repo.prepare(s, "next")?.run_id;
            write(
                &repo,
                run,
                Scope::default(),
                Change::Session {
                    remote_id: "remote".into(),
                },
            )?;
            write(
                &repo,
                run,
                scope.clone(),
                usage(
                    UsageScope::Session,
                    "total",
                    TokenUsage {
                        total: Some(total),
                        ..Default::default()
                    },
                    None,
                ),
            )?;
            write(
                &repo,
                run,
                Scope {
                    agent_id: Some("child".into()),
                    ..scope.clone()
                },
                usage(
                    UsageScope::Turn,
                    "child",
                    TokenUsage {
                        total: Some(990),
                        ..Default::default()
                    },
                    None,
                ),
            )?;
            finish(&repo, run)?;
            last = Some(run);
        }
        let fork = repo.fork_session_through(s, last.unwrap())?;
        for session in [s, fork] {
            let usage = repo.session_view(session)?.reported_usage();
            assert_eq!(usage.tokens.total, Some(240));
            assert_eq!(usage.cost_usd, None);
        }
        let samples = repo.workspace_usage()?;
        assert_eq!(
            samples.iter().map(|v| v.tokens).collect::<Vec<_>>(),
            vec![Some(100), Some(140)]
        );
        assert!(
            samples
                .iter()
                .all(|v| v.started_ms.is_some() && v.project_id == p && v.session_id == s)
        );
        repo.delete(s, false)?;
        let survivors = repo.workspace_usage()?;
        assert!(survivors.iter().all(|v| v.session_id == fork));
        assert_eq!(survivors.iter().filter_map(|u| u.tokens).sum::<u64>(), 240);
        Ok(())
    }

    #[test]
    fn claude_cache_and_cost_count_only_real_usage_and_legacy_dates_stay_unknown() -> Result<()> {
        let repo = Repository::memory()?;
        let p = repo.add_project(std::env::temp_dir())?;
        let s = repo.create_session(p)?;
        repo.selection(
            s,
            HarnessId::ClaudeCode,
            "sonnet".into(),
            ReasoningLevel::Default,
        )?;
        let run = repo.prepare(s, "hi")?.run_id;
        for (scope, id, cost) in [
            (UsageScope::Turn, "turn", Some(0.25)),
            (UsageScope::Model, "sonnet", Some(0.25)),
            (UsageScope::Message, "message", None),
        ] {
            write(
                &repo,
                run,
                Scope::default(),
                usage(
                    scope,
                    id,
                    TokenUsage {
                        input: Some(3),
                        output: Some(2),
                        cache_read: Some(11),
                        cache_write: Some(7),
                        ..Default::default()
                    },
                    cost,
                ),
            )?;
        }
        repo.db
            .execute("DELETE FROM run_origins WHERE run_id=?", [run.to_string()])?;
        let totals = repo.session_view(s)?.reported_usage();
        assert_eq!(totals.cost_usd, Some(0.25));
        assert_eq!(totals.tokens.total, Some(23));
        assert_eq!(totals.tokens.cache_read, Some(11));
        assert_eq!(totals.tokens.output, Some(2));
        let sample = repo.workspace_usage()?.pop().unwrap();
        assert_eq!(
            (
                sample.tokens,
                sample.cost_usd,
                sample.started_ms,
                sample.model.as_str()
            ),
            (Some(23), Some(0.25), None, "sonnet")
        );
        Ok(())
    }
    #[test]
    fn artifacts_use_original_cwd_and_exclude_prompt_attachments() -> Result<()> {
        let repo = Repository::memory()?;
        let root = std::env::temp_dir().canonicalize()?;
        let p = repo.add_project(root.clone())?;
        let s = repo.create_session(p)?;
        let run = repo.prepare(s, "create report")?.run_id;
        for (role, path, id) in [
            (Role::User, "input.pdf", "attached"),
            (Role::Assistant, "report.pdf", "output"),
        ] {
            write(
                &repo,
                run,
                Scope::default(),
                Change::Message(MessageView {
                    phase: None,
                    id: id.into(),
                    role,
                    blocks: vec![ContentBlock::File(Resource {
                        source: ResourceSource::Path(path.into()),
                        name: None,
                        media_type: None,
                        inline_text: None,
                    })],
                    state: RunState::Completed,
                    final_: true,
                }),
            )?;
        }
        finish(&repo, run)?;
        let dest = std::env::current_dir()?;
        repo.set_working_directory(s, &dest)?;
        let files = repo.artifact_files()?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, root.join("report.pdf"));
        Ok(())
    }
}
