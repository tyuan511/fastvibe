//! Desktop application state without GPUI, native CLI payloads or storage SQL.
mod archive;
pub use archive::{ArchivePlan, PendingArchive};
mod context;
pub use context::{CONTEXT_REFRESH_MS, LiveContextRead};
mod tool_times;
use crate::composer_keys::SendKey;
use crate::presentation::{
    DisplayRow, TextSize, TimelineEntry, project_display_turns, record_order, validate_response,
};
use anyhow::{Context, Result, ensure};
use fastvibe_core::{
    ReasoningLevel, Session,
    harness::{
        AgentCommand, AgentEvent, AgentRun, HarnessId, ModelSpec, RunState,
        approval::ApprovalMode,
        model::{
            Change, InteractionBody, InteractionReply, InteractionResponse, InteractionState,
            NormalizedEvent, Scope,
        },
        registry::HarnessRegistry,
    },
    repository::{
        MessageRepository, RecordedChange, Repository, SessionView, Snapshot, ViewCursor,
    },
};
use std::time::Instant;
use std::{
    cell::{Cell, Ref, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};
use tool_times::ToolTimes;
use uuid::Uuid;

pub struct Running {
    pub session_id: Uuid,
    run: AgentRun,
    working_directory: PathBuf,
    pub stopping: bool,
    steerable: bool,
    steering: HashSet<Uuid>,
    send_next: Option<Uuid>,
    pub submitted: HashSet<String>,
    pending_forms: HashMap<String, PendingForm>,
    legacy_requests: HashSet<String>,
    context: Option<context::LiveContext>,
    /// Wall-clock start stamp (`presentation::now_ms`), feeding the status
    /// line's elapsed timer.
    pub started_ms: u64,
}

struct PendingForm {
    scope: Scope,
    receipt: InteractionReply,
    page: Option<String>,
}

pub struct DraftDefaults {
    pub harness: HarnessId,
    pub model: String,
    pub reasoning: ReasoningLevel,
    pub config: std::collections::BTreeMap<String, fastvibe_core::ConfigValue>,
}

pub struct Controller {
    pub repo: Repository,
    pub registry: Rc<HarnessRegistry>,
    pub snapshot: Snapshot,
    pub view: Option<SessionView>,
    context_snapshot: Option<fastvibe_core::repository::ContextSnapshot>,
    pub timeline: Vec<TimelineEntry>,
    turn_index: HashMap<Uuid, TurnRevision>,
    tool_times: ToolTimes,
    draft_defaults: Option<DraftDefaults>,
    shared: Rc<Shared>,
}

struct TurnRevision {
    first_entry: usize,
    last_change: i64,
    last_edit: Option<i64>,
    edit_tools: HashSet<String>,
    limits: HashMap<usize, i64>,
}

fn index_change(
    timeline: &mut Vec<TimelineEntry>,
    turns: &mut HashMap<Uuid, TurnRevision>,
    view: &SessionView,
    change: &RecordedChange,
) {
    let turn = turns.entry(change.run_id).or_insert(TurnRevision {
        first_entry: timeline.len(),
        last_change: change.sequence,
        last_edit: None,
        edit_tools: HashSet::new(),
        limits: HashMap::new(),
    });
    match &change.event.change {
        Change::RateLimits(windows) => {
            if let Some(run) = view.runs.iter().rev().find(|r| r.run_id == change.run_id) {
                for window in windows {
                    if let Some(i) = run.view.rate_limits.iter().position(|r| {
                        r.scope.same_owner(&change.event.scope) && r.value.id == window.id
                    }) {
                        turn.limits.insert(i, change.sequence);
                    }
                }
            }
        }
        Change::Diff { .. } => turn.last_edit = Some(change.sequence),
        Change::Tool(tool) if !tool.files.is_empty() || turn.edit_tools.contains(&tool.id) => {
            turn.edit_tools.insert(tool.id.clone());
            turn.last_edit = Some(change.sequence);
        }
        _ => {}
    }
    turn.last_change = change.sequence;
    record_order(timeline, view, change);
}

struct SideRun {
    session: Uuid,
    directory: PathBuf,
    run: AgentRun,
}

#[derive(Default)]
struct Shared {
    archiving: RefCell<HashSet<Uuid>>,
    deleting: RefCell<HashSet<Uuid>>,
    preparing_checkouts: RefCell<HashSet<Uuid>>,
    forking: Arc<Mutex<HashMap<Uuid, Uuid>>>,
    visible_sessions: RefCell<Vec<Uuid>>,
    send_key: Cell<SendKey>,
    text_size: Cell<TextSize>,
    catalogs: RefCell<HashMap<HarnessId, Vec<ModelSpec>>>,
    catalog_errors: RefCell<HashMap<HarnessId, String>>,
    running: RefCell<HashMap<Uuid, Running>>,
    side_runs: RefCell<HashMap<Uuid, SideRun>>,
    git_operations: Arc<Mutex<HashMap<PathBuf, GitActivity>>>,
}

struct ForkInProgress {
    session: Uuid,
    active: Arc<Mutex<HashMap<Uuid, Uuid>>>,
}

impl Drop for ForkInProgress {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(&self.session);
    }
}

/// Keep the confirmed sessions idle while the window asks what to do with their worktrees.
#[must_use]
pub struct PendingDeletion {
    shared: Rc<Shared>,
    ids: Vec<Uuid>,
    include_archived: bool,
}

impl PendingDeletion {
    pub fn finish(self, controller: &Controller) -> Result<()> {
        ensure!(
            Rc::ptr_eq(&self.shared, &controller.shared),
            "会话工作区已更改"
        );
        controller.repo.edit_sessions(
            &self.ids,
            fastvibe_core::repository::SessionEdit::Delete {
                include_archived: self.include_archived,
            },
        )?;
        Ok(())
    }
}

impl Drop for PendingDeletion {
    fn drop(&mut self) {
        let mut deleting = self.shared.deleting.borrow_mut();
        for id in &self.ids {
            deleting.remove(id);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitActivity {
    Checkout,
    Create,
    Pull,
    Fetch,
    Push,
    Publish,
    CreatePullRequest,
    RemoveWorktree,
}

impl GitActivity {
    fn changes_files(self) -> bool {
        matches!(
            self,
            Self::Checkout | Self::Create | Self::Pull | Self::RemoveWorktree
        )
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Checkout => "切换分支",
            Self::Create => "创建分支",
            Self::Pull => "拉取更新",
            Self::Fetch => "获取远端更新",
            Self::Push => "推送提交",
            Self::Publish => "发布分支",
            Self::CreatePullRequest => "创建拉取请求",
            Self::RemoveWorktree => "移除工作树",
        }
    }
}

/// The Git operation owns this lease, so dropping its originating pane cannot
/// unlock a checkout that is still in progress on a background thread.
#[must_use]
pub struct WorktreeSwitch {
    root: PathBuf,
    operations: Arc<Mutex<HashMap<PathBuf, GitActivity>>>,
}

impl Drop for WorktreeSwitch {
    fn drop(&mut self) {
        self.operations.lock().unwrap().remove(&self.root);
    }
}

impl Controller {
    pub fn new(repo: Repository, registry: HarnessRegistry) -> Result<Self> {
        let catalogs = registry
            .list()
            .iter()
            .map(|h| (h.id(), h.model_catalog()))
            .collect();
        let send_key = repo.preference_value("send_key")?.unwrap_or_default();
        let text_size = repo.preference_value("text_size")?.unwrap_or_default();
        Self::load(
            repo,
            Rc::new(registry),
            Rc::new(Shared {
                send_key: Cell::new(send_key),
                text_size: Cell::new(text_size),
                catalogs: RefCell::new(catalogs),
                ..Default::default()
            }),
        )
    }
    /// Report the chats displayed by the window, including each unfolded split pane.
    pub fn show_sessions(&mut self, sessions: Vec<Uuid>) -> Result<()> {
        let mut previous = self.shared.visible_sessions.borrow_mut();
        if *previous == sessions {
            return Ok(());
        }
        let entered: Vec<_> = sessions
            .iter()
            .filter(|id| !previous.contains(id))
            .copied()
            .collect();
        self.repo.mark_sessions_read(&entered)?;
        for chat in &mut self.snapshot.sessions {
            if entered.contains(&chat.id) {
                chat.unread = false;
            }
        }
        *previous = sessions;
        Ok(())
    }

    pub fn is_session_shown(&self, id: Uuid) -> bool {
        self.shared.visible_sessions.borrow().contains(&id)
    }

    pub fn mark_session_unread(&mut self, id: Uuid, unread: bool) -> Result<()> {
        self.mark_sessions_unread(&[id], unread)?;
        self.refresh()
    }

    pub fn mark_sessions_unread(&self, ids: &[Uuid], unread: bool) -> Result<()> {
        ensure!(
            !unread || !ids.iter().any(|id| self.is_session_shown(*id)),
            "正在显示的会话已读"
        );
        self.repo
            .edit_sessions(ids, fastvibe_core::repository::SessionEdit::Unread(unread))
            .map(drop)
    }

    pub fn stop_sessions(&mut self, ids: &[Uuid]) -> Result<()> {
        let runs = self.running();
        let targets = ids
            .iter()
            .map(|id| {
                runs.iter()
                    .find(|(_, r)| r.session_id == *id)
                    .map(|(run, _)| *run)
                    .context("会话已停止")
            })
            .collect::<Result<Vec<_>>>()?;
        drop(runs);
        for run in targets {
            self.stop(run)?;
        }
        Ok(())
    }

    pub fn has_running_side_chat(&self, session: Uuid) -> bool {
        self.shared
            .side_runs
            .borrow()
            .values()
            .any(|side| side.session == session)
    }

    pub fn delete_listed_sessions(&self, ids: &[Uuid]) -> Result<()> {
        self.begin_deletion(ids, false)?.finish(self)
    }

    pub fn session_closing(&self, id: Uuid) -> Option<&'static str> {
        if self.shared.deleting.borrow().contains(&id) {
            Some("会话正在删除")
        } else {
            self.archiving(id).then_some("会话正在归档")
        }
    }

    pub fn begin_deletion(&self, ids: &[Uuid], include_archived: bool) -> Result<PendingDeletion> {
        for &id in ids {
            if let Some(message) = self.session_closing(id) {
                anyhow::bail!("{message}");
            }
            let session = self.repo.session(id)?;
            ensure!(
                !session.state.is_active()
                    && !session.checkout_pending()
                    && !self.preparing_checkout(id)
                    && !self.has_running_side_chat(id),
                "会话正在运行或准备工作树"
            );
            ensure!(include_archived || !session.archived, "会话已归档");
        }
        self.shared.deleting.borrow_mut().extend(ids);
        Ok(PendingDeletion {
            shared: self.shared.clone(),
            ids: ids.to_vec(),
            include_archived,
        })
    }

    pub fn send_key(&self) -> SendKey {
        self.shared.send_key.get()
    }
    pub fn set_send_key(&self, key: SendKey) -> Result<()> {
        self.repo.set_preference_value("send_key", &key)?;
        self.shared.send_key.set(key);
        Ok(())
    }
    pub fn text_size(&self) -> TextSize {
        self.shared.text_size.get()
    }
    pub fn set_text_size(&self, size: TextSize) -> Result<()> {
        self.repo.set_preference_value("text_size", &size)?;
        self.shared.text_size.set(size);
        Ok(())
    }
    pub fn for_pane(&self, slot: Uuid) -> Result<Self> {
        Self::load(
            self.repo.for_pane(slot)?,
            self.registry.clone(),
            self.shared.clone(),
        )
    }
    pub fn forget_pane(&self, slot: Uuid) -> Result<()> {
        self.repo.forget_pane(slot)
    }
    fn load(repo: Repository, registry: Rc<HarnessRegistry>, shared: Rc<Shared>) -> Result<Self> {
        let mut this = Self {
            repo,
            registry,
            snapshot: Snapshot::default(),
            view: None,
            context_snapshot: None,
            timeline: vec![],
            turn_index: HashMap::new(),
            tool_times: ToolTimes::default(),
            draft_defaults: None,
            shared,
        };
        this.reload_selection()?;
        Ok(this)
    }
    pub fn active(&self) -> Option<&Session> {
        self.snapshot
            .sessions
            .iter()
            .find(|s| Some(s.id) == self.snapshot.active_session)
    }
    pub fn running(&self) -> Ref<'_, HashMap<Uuid, Running>> {
        self.shared.running.borrow()
    }
    pub fn running_session(&self, run: Uuid) -> Option<Uuid> {
        self.running().get(&run).map(|r| r.session_id)
    }
    pub fn catalogs(&self) -> Ref<'_, HashMap<HarnessId, Vec<ModelSpec>>> {
        self.shared.catalogs.borrow()
    }
    pub fn catalog_errors(&self) -> Ref<'_, HashMap<HarnessId, String>> {
        self.shared.catalog_errors.borrow()
    }
    pub fn active_run(&self) -> Option<(Uuid, Ref<'_, Running>)> {
        let runs = self.running();
        let id = *runs
            .iter()
            .find(|(_, r)| Some(r.session_id) == self.snapshot.active_session)?
            .0;
        Some((id, Ref::map(runs, |runs| &runs[&id])))
    }
    pub fn switching_worktree(&self, cwd: &Path) -> bool {
        self.shared
            .git_operations
            .lock()
            .unwrap()
            .iter()
            .any(|(root, op)| op.changes_files() && cwd.starts_with(root))
    }

    pub fn worktree_in_use(&self, root: &Path) -> bool {
        self.running()
            .values()
            .any(|run| run.working_directory.starts_with(root))
            || self
                .shared
                .side_runs
                .borrow()
                .values()
                .any(|side| side.directory.starts_with(root))
    }

    pub fn git_activity(&self, root: &Path) -> Option<GitActivity> {
        self.shared
            .git_operations
            .lock()
            .unwrap()
            .get(root)
            .copied()
    }
    pub fn begin_worktree_switch(&self, root: &Path) -> Result<WorktreeSwitch> {
        self.begin_git_operation(root, GitActivity::Checkout)
    }
    pub fn begin_git_operation(
        &self,
        root: &Path,
        activity: GitActivity,
    ) -> Result<WorktreeSwitch> {
        let root = root.canonicalize()?;
        ensure!(
            !activity.changes_files() || !self.worktree_in_use(&root),
            "工作树正在使用中，请在运行结束后{}",
            activity.label()
        );
        let operations = self.shared.git_operations.clone();
        {
            let mut active = operations.lock().unwrap();
            ensure!(
                !active.iter().any(|(dir, job)| dir == &root
                    || (activity.changes_files()
                        && job.changes_files()
                        && (dir.starts_with(&root) || root.starts_with(dir)))),
                "该工作树已有 Git 操作正在进行"
            );
            active.insert(root.clone(), activity);
        }
        Ok(WorktreeSwitch { root, operations })
    }

    pub fn can_ask_side(&self) -> bool {
        self.active().is_some_and(|s| {
            !s.archived
                && self.session_closing(s.id).is_none()
                && self
                    .registry
                    .get(s.harness)
                    .is_some_and(|h| h.supports_side_chat())
        })
    }

    pub fn ask_side(
        &self,
        session: Uuid,
        question: &str,
        quote: &str,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        if let Some(message) = self.session_closing(session) {
            anyhow::bail!("{message}");
        }
        let chat = self.repo.session(session)?;
        ensure!(
            !self.switching_worktree(&chat.working_directory),
            "工作树正在切换分支"
        );
        let driver = self.registry.get(chat.harness).context("助手不可用")?;
        ensure!(driver.supports_side_chat(), "当前助手不支持侧聊");
        let (id, request) = self.repo.prepare_side_question(session, question, quote)?;
        match driver.side_question(request) {
            Ok(run) => {
                let rx = run.events.clone();
                self.shared.side_runs.borrow_mut().insert(
                    id,
                    SideRun {
                        session,
                        directory: chat.working_directory,
                        run,
                    },
                );
                Ok((id, rx))
            }
            Err(e) => {
                self.repo.apply_side_events(
                    id,
                    &[AgentEvent::Finished {
                        state: RunState::Failed,
                        error: Some(e.to_string()),
                    }],
                )?;
                Err(e)
            }
        }
    }

    pub fn receive_side(&self, id: Uuid, events: &[AgentEvent]) -> Result<()> {
        if events
            .iter()
            .any(|e| matches!(e, AgentEvent::Finished { .. }))
        {
            self.shared.side_runs.borrow_mut().remove(&id);
        }
        self.repo.apply_side_events(id, events)
    }

    pub fn stop_side(&self, id: Uuid) -> Result<()> {
        self.repo.stop_side_question(id)?;
        if let Some(side) = self.shared.side_runs.borrow().get(&id) {
            side.run.stop();
        }
        Ok(())
    }

    pub fn clear_side(&self, session: Uuid) -> Result<()> {
        self.repo.clear_side_history(session)?;
        for side in self
            .shared
            .side_runs
            .borrow()
            .values()
            .filter(|side| side.session == session)
        {
            side.run.stop();
        }
        Ok(())
    }

    pub fn set_working_directory(&mut self, session: Uuid, path: &Path) -> Result<()> {
        if let Some(message) = self.session_closing(session) {
            anyhow::bail!("{message}");
        }
        let current = self.repo.session(session)?;
        let path = path.canonicalize().context("工作目录不存在")?;
        ensure!(
            !self.switching_worktree(&current.working_directory) && !self.switching_worktree(&path),
            "工作树正在切换分支"
        );
        self.repo.set_working_directory(session, &path)?;
        self.refresh()
    }
    pub fn add_project(&mut self, path: PathBuf) -> Result<Uuid> {
        let id = self.repo.add_project(path)?;
        self.reload_selection()?;
        Ok(id)
    }
    pub fn select_project(&mut self, id: Uuid) -> Result<()> {
        self.repo.select_project(id)?;
        self.reload_selection()
    }
    pub fn choose_chat_project(&mut self, project: Option<Uuid>) -> Result<()> {
        self.repo.choose_chat_project(project)?;
        self.reload_selection()
    }
    pub fn select_session(&mut self, id: Uuid) -> Result<()> {
        self.draft_defaults = None;
        self.repo.select_session(id)?;
        self.reload_selection()
    }
    pub fn draft_defaults(&self) -> Option<&DraftDefaults> {
        self.draft_defaults.as_ref()
    }
    fn capture_draft_defaults(&self) -> Option<DraftDefaults> {
        if let Some(previous) = self
            .active()
            .filter(|s| self.registry.get(s.harness).is_some())
        {
            let mut config = previous.config.clone();
            // Full access belongs to the session in which it was explicitly selected.
            if matches!(previous.harness, HarnessId::Codex | HarnessId::ClaudeCode)
                && ApprovalMode::configured(previous.harness, &config) == ApprovalMode::FullAccess
            {
                config.remove("approval_mode");
            }
            return Some(DraftDefaults {
                harness: previous.harness,
                model: previous.model.clone(),
                reasoning: previous.reasoning,
                config,
            });
        }
        if let Some(defaults) = &self.draft_defaults {
            return Some(DraftDefaults {
                harness: defaults.harness,
                model: defaults.model.clone(),
                reasoning: defaults.reasoning,
                config: defaults.config.clone(),
            });
        }
        if self.registry.get(HarnessId::Codex).is_none()
            && let Some(harness) = self.registry.list().first()
        {
            return Some(DraftDefaults {
                harness: harness.id(),
                model: "default".into(),
                reasoning: ReasoningLevel::Default,
                config: Default::default(),
            });
        }
        None
    }
    /// Enter the unsent new-chat composer without creating a database session yet.
    pub fn begin_new_chat(&mut self) -> Result<()> {
        self.begin_new_chat_in(self.snapshot.active_project)
    }
    /// Enter the unsent new-chat composer for a specific project without creating a database session yet.
    pub fn begin_new_chat_in(&mut self, project: Option<Uuid>) -> Result<()> {
        let defaults = self.capture_draft_defaults();
        if let Some(project_id) = project
            && self
                .snapshot
                .projects
                .iter()
                .any(|p| p.id == project_id && !p.archived)
        {
            self.repo.select_project(project_id)?;
        } else {
            self.repo.clear_selection()?;
        }
        self.draft_defaults = defaults;
        self.reload_selection()
    }
    pub fn new_session(&mut self) -> Result<Uuid> {
        let defaults = self.capture_draft_defaults();
        self.draft_defaults = None;
        let id = self.repo.create_chat(self.snapshot.active_project)?;
        // A new conversation retains the user's current harness/model choice.
        if let Some(defaults) = defaults {
            self.repo
                .selection(id, defaults.harness, defaults.model, defaults.reasoning)?;
            self.repo.configure(id, defaults.config)?;
        }
        self.reload_selection()?;
        Ok(id)
    }
    pub fn save_draft(&mut self, id: Uuid, text: String) -> Result<()> {
        self.repo.draft(id, text.clone())?;
        if let Some(session) = self.snapshot.sessions.iter_mut().find(|s| s.id == id) {
            session.draft = text;
        }
        Ok(())
    }
    pub fn choose(
        &mut self,
        harness: HarnessId,
        model: String,
        effort: ReasoningLevel,
    ) -> Result<()> {
        let session = self.active().context("请先新建会话")?;
        ensure!(
            self.registry.get(harness).is_some(),
            "Harness 未注册：{}",
            harness.key()
        );
        self.repo.selection(session.id, harness, model, effort)?;
        self.snapshot = self.repo.snapshot()?;
        Ok(())
    }
    pub fn catalog_result(&mut self, id: HarnessId, result: Result<Vec<ModelSpec>, String>) {
        match result {
            Ok(models) => {
                self.shared.catalogs.borrow_mut().insert(id, models);
                self.shared.catalog_errors.borrow_mut().remove(&id);
            }
            Err(error) => {
                self.shared.catalog_errors.borrow_mut().insert(id, error);
            }
        }
    }
    pub fn configure(
        &mut self,
        id: Uuid,
        mut config: std::collections::BTreeMap<String, fastvibe_core::ConfigValue>,
    ) -> Result<()> {
        use fastvibe_core::{ConfigOptionKind, ConfigValue};
        let session = self.repo.session(id)?;
        let catalogs = self.catalogs();
        let model = catalogs
            .get(&session.harness)
            .and_then(|models| models.iter().find(|m| m.id == session.model))
            .context("模型配置不可用")?;
        for (id, value) in &config {
            let field = model
                .config_options
                .iter()
                .find(|f| f.id == *id)
                .context("未知模型选项")?;
            ensure!(
                match (&field.kind, value) {
                    (ConfigOptionKind::Text, ConfigValue::String(_))
                    | (ConfigOptionKind::Boolean, ConfigValue::Bool(_))
                    | (ConfigOptionKind::Number, ConfigValue::Number(_)) => true,
                    (ConfigOptionKind::Select, ConfigValue::String(s)) =>
                        field.options.iter().any(|o| o.value == *s),
                    _ => false,
                },
                "无效配置：{}",
                field.label
            );
        }
        for key in ["approval_mode", "plan_mode"] {
            if !config.contains_key(key)
                && let Some(value) = session.config.get(key)
            {
                config.insert(key.into(), value.clone());
            }
        }
        drop(catalogs);
        self.repo.configure(id, config)?;
        self.snapshot = self.repo.snapshot()?;
        Ok(())
    }
    pub fn set_model_toggle(&mut self, id: Uuid, key: &str, checked: bool) -> Result<()> {
        let session = self.repo.session(id)?;
        ensure!(
            self.catalogs()
                .get(&session.harness)
                .into_iter()
                .flatten()
                .find(|m| m.id == session.model)
                .is_some_and(|m| m
                    .config_options
                    .iter()
                    .any(|f| f.id == key && f.kind == fastvibe_core::ConfigOptionKind::Boolean)),
            "此模型不支持该开关"
        );
        let mut settings = session.config;
        settings.insert(key.into(), fastvibe_core::ConfigValue::Bool(checked));
        self.repo.configure(id, settings)?;
        self.snapshot = self.repo.snapshot()?;
        Ok(())
    }
    pub fn set_approval_mode(&mut self, id: Uuid, mode: &str) -> Result<()> {
        let session = self.repo.session(id)?;
        let driver = self
            .registry
            .get(session.harness)
            .context("当前助手不可用")?;
        let choices = driver.approval_modes();
        let legacy_ask = session.harness == HarnessId::Codex
            && mode == "ask"
            && choices.contains(&ApprovalMode::WorkspaceWrite);
        ensure!(
            legacy_ask || choices.iter().any(|m| m.key() == mode),
            "当前助手不支持该权限模式"
        );
        self.repo.set_approval_mode(id, session.harness, mode)?;
        self.snapshot = self.repo.snapshot()?;
        Ok(())
    }
    /// Keep this repository connection alive. Opening another recovering
    /// Repository here would interrupt the run that was just prepared.
    pub fn submit(&mut self, prompt: &str) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        let session = self.snapshot.active_session.context("请先新建会话")?;
        self.start_submission(session, |repo, id| repo.prepare_draft(id, prompt))
    }
    pub fn submit_for(
        &mut self,
        session_id: Uuid,
        prompt: &str,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        self.start_submission(session_id, |repo, id| repo.prepare_background(id, prompt))
    }

    pub fn start_queued(
        &mut self,
        session: Uuid,
        item: Uuid,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        self.start_submission(session, |repo, id| repo.prepare_queued(id, item))
    }

    pub fn retry_failed(
        &mut self,
        session: Uuid,
        run: Uuid,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        self.start_submission(session, |repo, id| repo.prepare_retry(id, run))
    }

    pub fn resume_interrupted(
        &mut self,
        session: Uuid,
        run: Uuid,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        self.start_submission(session, |repo, id| repo.prepare_continue(id, run))
    }

    pub fn can_steer(&self) -> bool {
        self.active_run()
            .is_some_and(|(_, run)| run.steerable && !run.stopping)
    }

    pub fn steer_pending(&self, item: Uuid) -> bool {
        self.active_run()
            .is_some_and(|(_, run)| run.steering.contains(&item) || run.send_next == Some(item))
    }

    pub fn send_queued_now(&self, run_id: Uuid, item: Uuid) -> Result<()> {
        let mut runs = self.shared.running.borrow_mut();
        let run = runs.get_mut(&run_id).context("此轮已经结束")?;
        ensure!(
            !run.stopping && !run.steering.contains(&item),
            "正在处理此消息"
        );
        if run.steerable {
            let (prompt, attachments) = self.repo.queued_input(run.session_id, item)?;
            run.run
                .respond(AgentCommand::Steer {
                    item_id: item,
                    prompt,
                    attachments,
                })
                .map_err(|_| anyhow::anyhow!("消息未发出，已保留在队列中"))?;
            run.steering.insert(item);
        } else {
            self.repo.prioritize_queued(run.session_id, item)?;
            run.send_next = Some(item);
            run.stopping = true;
            run.run.stop();
        }
        Ok(())
    }

    pub fn next_queued(&self, session: Uuid) -> Result<Option<Uuid>> {
        let s = self.repo.session(session)?;
        Ok((!s.queue_paused && !s.archived && !s.state.is_active())
            .then(|| s.queue.first().map(|item| item.id))
            .flatten())
    }

    fn start_submission(
        &mut self,
        session_id: Uuid,
        prepare: impl FnOnce(&Repository, Uuid) -> Result<fastvibe_core::repository::PreparedRun>,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        let session = self.repo.session(session_id)?;
        self.validate_submission(&session)?;
        let prepared = prepare(&self.repo, session.id)?;
        self.launch_prepared(prepared)
    }

    pub fn preparing_checkout(&self, id: Uuid) -> bool {
        self.shared.preparing_checkouts.borrow().contains(&id)
    }

    pub fn forking(&self, id: Uuid) -> bool {
        self.forking_run(id).is_some()
    }

    pub fn forking_run(&self, id: Uuid) -> Option<Uuid> {
        self.shared.forking.lock().unwrap().get(&id).copied()
    }

    pub fn prepare_fork_job(
        &self,
        id: Uuid,
        through: Uuid,
        location: fastvibe_core::repository::ForkLocation,
    ) -> Result<impl FnOnce() -> Result<Uuid> + Send + use<>> {
        if let Some(message) = self.session_closing(id) {
            anyhow::bail!("{message}");
        }
        let source = self.repo.session(id)?;
        ensure!(
            !source.archived && !self.preparing_checkout(id) && !source.checkout_pending(),
            "会话已归档或正在准备工作树"
        );
        let repo = self.repo.worker_connection()?;
        let active = self.shared.forking.clone();
        {
            let mut jobs = active.lock().unwrap();
            let std::collections::hash_map::Entry::Vacant(job) = jobs.entry(id) else {
                anyhow::bail!("正在分叉此会话");
            };
            job.insert(through);
        }
        let guard = ForkInProgress {
            session: id,
            active,
        };
        Ok(move || {
            let _guard = guard;
            repo.create_session_fork(&source, through, location)
        })
    }

    pub fn prepare_checkout_job(
        &self,
        id: Uuid,
        prompt: String,
    ) -> Result<impl FnOnce() -> Result<fastvibe_core::repository::PreparedRun> + Send + use<>>
    {
        self.prepare_checkout_after(id, prompt, None)
    }

    pub fn prepare_checkout_after(
        &self,
        id: Uuid,
        prompt: String,
        action: Option<fastvibe_core::repository::SetupAction>,
    ) -> Result<impl FnOnce() -> Result<fastvibe_core::repository::PreparedRun> + Send + use<>>
    {
        let session = self.repo.session(id)?;
        self.validate_submission(&session)?;
        let repo = self.repo.worker_connection()?;
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == session.project_id)
            .context("项目已更改")?
            .clone();
        ensure!(
            self.shared.preparing_checkouts.borrow_mut().insert(id),
            "正在准备工作树"
        );
        Ok(move || {
            if let Some(action) = action {
                repo.resolve_selected_setup(&session, &project, action)?;
            }
            repo.prepare_matching_draft(&session, &project, &prompt)
        })
    }

    pub fn finish_checkout_job(
        &mut self,
        id: Uuid,
        result: Result<fastvibe_core::repository::PreparedRun>,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        self.shared.preparing_checkouts.borrow_mut().remove(&id);
        self.launch_prepared(result?)
    }

    fn validate_submission(&self, session: &Session) -> Result<()> {
        if let Some(message) = self.session_closing(session.id) {
            anyhow::bail!("{message}");
        }
        let working_directory = session
            .working_directory
            .canonicalize()
            .unwrap_or_else(|_| session.working_directory.clone());
        ensure!(
            !self.switching_worktree(&working_directory),
            "工作树正在切换分支"
        );
        ensure!(
            self.registry.get(session.harness).is_some(),
            "当前助手不可用"
        );
        ensure!(
            !self.preparing_checkout(session.id)
                && !self.running().values().any(|r| r.session_id == session.id),
            "会话仍在运行"
        );
        Ok(())
    }

    fn launch_prepared(
        &mut self,
        mut prepared: fastvibe_core::repository::PreparedRun,
    ) -> Result<(Uuid, async_channel::Receiver<AgentEvent>)> {
        let harness = self
            .registry
            .get(prepared.harness)
            .context("当前助手不可用")?;
        let working_directory = prepared
            .request
            .working_directory
            .canonicalize()
            .unwrap_or_else(|_| prepared.request.working_directory.clone());
        let defaults = self
            .catalogs()
            .get(&prepared.harness)
            .and_then(|models| {
                models
                    .iter()
                    .find(|m| m.id == prepared.request.model.as_deref().unwrap_or("default"))
            })
            .map(|m| {
                m.config_options
                    .iter()
                    .filter_map(|o| o.default.clone().map(|v| (o.id.clone(), v)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (key, value) in defaults {
            prepared.request.config.entry(key).or_insert(value);
        }
        let id = prepared.run_id;
        let run = self.registry.run(harness.clone(), prepared.request);
        let events = run.events.clone();
        self.shared.running.borrow_mut().insert(
            id,
            Running {
                session_id: prepared.session_id,
                working_directory,
                run,
                stopping: false,
                steerable: harness.capabilities().steering,
                steering: HashSet::new(),
                send_next: None,
                submitted: HashSet::new(),
                pending_forms: HashMap::new(),
                legacy_requests: HashSet::new(),
                context: harness
                    .supports_context_report()
                    .then(context::LiveContext::default),
                started_ms: crate::presentation::now_ms(),
            },
        );
        self.refresh()?;
        Ok((id, events))
    }
    pub fn receive(&mut self, run_id: Uuid, event: &AgentEvent) -> Result<()> {
        self.receive_batch(run_id, std::slice::from_ref(event))
    }
    /// Each event is journaled in arrival order. Refreshing the visible
    /// snapshot once per delivery batch keeps token bursts off the layout path.
    pub fn receive_batch(&mut self, run_id: Uuid, events: &[AgentEvent]) -> Result<()> {
        self.receive_live_batch(run_id, events).map(drop)
    }
    /// Links explicitly accepted in a pane become actionable once the driver writes its reply.
    pub fn receive_live_batch(
        &mut self,
        run_id: Uuid,
        events: &[AgentEvent],
    ) -> Result<Vec<String>> {
        let mut first_error = None;
        let mut pages = Vec::new();
        for event in events {
            match self.record_event(run_id, event) {
                Ok(Some(url)) => pages.push(url),
                Ok(None) => {}
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        let refreshed = self.refresh();
        if let Some(error) = first_error {
            return Err(error);
        }
        refreshed?;
        Ok(pages)
    }
    fn record_event(&mut self, run_id: Uuid, event: &AgentEvent) -> Result<Option<String>> {
        // Event receivers may outlive a selection, but never own the selection.
        if matches!(event, AgentEvent::Finished { .. })
            && let Some(run) = self.shared.running.borrow_mut().get_mut(&run_id)
            && !run.steering.is_empty()
        {
            let session = self.repo.session(run.session_id)?;
            run.steering
                .retain(|id| session.queue.iter().any(|q| q.id == *id));
            if !run.steering.is_empty() {
                self.repo.apply(
                    run_id,
                    &AgentEvent::Notice {
                        retry: None,
                        level: fastvibe_core::harness::NoticeLevel::Warning,
                        text: "本轮结束前仍有跟进消息未收到送达确认。请检查暂停的消息队列。".into(),
                    },
                )?;
            }
        }
        self.repo
            .apply_while_viewing(run_id, event, &self.shared.visible_sessions.borrow())?;
        let mut runs = self.shared.running.borrow_mut();
        let mut open = None;
        if let (Some(run), AgentEvent::Normalized(change)) = (runs.get_mut(&run_id), event) {
            match &change.change {
                Change::InteractionReply { id, reply } => {
                    if let Some(pending) = run.pending_forms.get(id)
                        && pending.scope.same_owner(&change.scope)
                        && pending.receipt == *reply
                    {
                        open = run.pending_forms.remove(id).and_then(|p| p.page);
                    }
                }
                // SDK adapters can acknowledge a form directly with a typed resolution.
                Change::InteractionResolved {
                    id,
                    state: InteractionState::Resolved,
                } => {
                    if run
                        .pending_forms
                        .get(id)
                        .is_some_and(|p| p.scope.same_owner(&change.scope))
                        && let Some(pending) = run.pending_forms.remove(id)
                    {
                        self.repo.apply(
                            run_id,
                            &AgentEvent::Normalized(Box::new(NormalizedEvent {
                                scope: pending.scope,
                                change: Change::InteractionReply {
                                    id: id.clone(),
                                    reply: pending.receipt,
                                },
                            })),
                        )?;
                        open = pending.page;
                    }
                }
                _ => {}
            }
            if run.stopping {
                open = None;
            }
        }
        if let (
            Some(run),
            AgentEvent::QuestionRequest { request_id, .. }
            | AgentEvent::PermissionRequest { request_id, .. },
        ) = (runs.get_mut(&run_id), event)
        {
            run.legacy_requests.insert(request_id.clone());
        }
        if let AgentEvent::SteerResult { item_id, outcome } = event
            && let Some(run) = runs.get_mut(&run_id)
        {
            run.steering.remove(item_id);
            if matches!(outcome, fastvibe_core::harness::SteerOutcome::Rejected(_)) {
                self.repo.pause_queue(run.session_id, true)?;
            }
        }
        if let AgentEvent::Finished { state, .. } = event {
            if let Some(run) = runs.remove(&run_id) {
                if !run.steering.is_empty() || (run.stopping && run.send_next.is_none()) {
                    self.repo.pause_queue(run.session_id, true)?;
                } else if run.send_next.is_some()
                    && matches!(state, RunState::Stopped | RunState::Completed)
                {
                    self.repo.pause_queue(run.session_id, false)?;
                }
            }
        } else {
            let resolved = match event {
                AgentEvent::RequestResolved { request_id } => Some(request_id),
                AgentEvent::Normalized(event) => match &event.change {
                    fastvibe_core::harness::model::Change::InteractionResolved { id, .. } => {
                        Some(id)
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(id) = resolved
                && let Some(run) = runs.get_mut(&run_id)
            {
                run.submitted.remove(id);
                run.legacy_requests.remove(id);
                run.pending_forms.remove(id);
            }
        }
        Ok(open)
    }
    pub fn disconnected(&mut self, run_id: Uuid) -> Result<()> {
        if self.running().contains_key(&run_id) {
            self.receive(
                run_id,
                &AgentEvent::Finished {
                    state: RunState::Failed,
                    error: Some("连接意外中断，本轮未完成".into()),
                },
            )?;
        }
        Ok(())
    }
    pub fn stop(&mut self, id: Uuid) -> Result<()> {
        let mut runs = self.shared.running.borrow_mut();
        let running = runs.get_mut(&id).context("运行已结束")?;
        running.stopping = true;
        running.send_next = None;
        running.run.stop();
        Ok(())
    }
    pub fn answer_followup(
        &mut self,
        run: Uuid,
        request: &str,
        answers: std::collections::BTreeMap<String, Vec<String>>,
    ) -> Result<Option<(Uuid, async_channel::Receiver<AgentEvent>)>> {
        let session = self.snapshot.active_session.context("会话未打开")?;
        let queued = self
            .repo
            .queue_question_answer(session, run, request, answers)?;
        self.refresh()?;
        let Some(item) = queued else { return Ok(None) };
        let running = self
            .active_run()
            .map(|(id, r)| (id, r.steerable && !r.stopping));
        match running {
            Some((id, true)) => {
                self.send_queued_now(id, item)?;
                Ok(None)
            }
            Some((_, false)) => {
                self.repo.prioritize_queued(session, item)?;
                self.refresh()?;
                Ok(None)
            }
            None => self.start_queued(session, item).map(Some),
        }
    }

    pub fn answer_plan_review(
        &mut self,
        run: Uuid,
        request: &str,
        response: &InteractionResponse,
    ) -> Result<Option<(Uuid, async_channel::Receiver<AgentEvent>)>> {
        let session = self.active().context("会话未打开")?;
        if let Some(message) = self.session_closing(session.id) {
            anyhow::bail!("{message}");
        }
        if matches!(response, InteractionResponse::RevisePlan { .. })
            || matches!(response, InteractionResponse::Choice(id) if id == "approve")
        {
            self.validate_submission(session)?;
        }
        match self
            .repo
            .answer_plan_review(session.id, run, request, response)?
        {
            Some(prepared) => self.launch_prepared(prepared).map(Some),
            None => {
                self.refresh()?;
                Ok(None)
            }
        }
    }

    pub fn respond(
        &mut self,
        run_id: Uuid,
        request_id: &str,
        response: InteractionResponse,
    ) -> Result<()> {
        let mut runs = self.shared.running.borrow_mut();
        let running = runs.get_mut(&run_id).context("运行已结束")?;
        ensure!(!running.stopping, "正在停止");
        ensure!(
            !running.submitted.contains(request_id),
            "回答已发送，正在等待确认"
        );
        let view = self.repo.session_view(running.session_id)?;
        let request = view
            .runs
            .iter()
            .find(|r| r.run_id == run_id)
            .and_then(|r| {
                r.view
                    .interactions
                    .iter()
                    .find(|i| i.value.id == request_id)
            })
            .context("问题已撤回")?;
        ensure!(
            request.value.state == InteractionState::Pending,
            "问题已结束"
        );
        ensure!(request.value.followup.is_none(), "此问题通过跟进消息回答");
        validate_response(&request.value, &response)?;
        let receipt = request.value.recordable_reply(&response);
        let command = if running.legacy_requests.contains(request_id) {
            match response {
                InteractionResponse::Choice(id) => AgentCommand::PermissionResponse {
                    request_id: request_id.into(),
                    approved: id == "approve",
                },
                InteractionResponse::Cancel => AgentCommand::PermissionResponse {
                    request_id: request_id.into(),
                    approved: false,
                },
                InteractionResponse::Answers(mut answers) => AgentCommand::QuestionResponse {
                    request_id: request_id.into(),
                    answer: answers.remove("answer").context("缺少回答")?.join("\n"),
                },
                _ => anyhow::bail!("当前请求不支持此回答"),
            }
        } else {
            AgentCommand::Interact {
                request_id: request_id.into(),
                response,
            }
        };
        running
            .run
            .respond(command)
            .map_err(|_| anyhow::anyhow!("回答未发送，请重试"))?;
        running.submitted.insert(request_id.into());
        if let Some(reply) = receipt {
            if let InteractionBody::Form { url, .. } = &request.value.body {
                let page = url
                    .as_deref()
                    .filter(|_| matches!(&reply, InteractionReply::Choice(id) if id == "open"))
                    .and_then(fastvibe_core::harness::form_web_url);
                running.pending_forms.insert(
                    request_id.into(),
                    PendingForm {
                        scope: request.scope.clone(),
                        receipt: reply,
                        page,
                    },
                );
                return Ok(());
            }
            self.repo
                .apply(
                    run_id,
                    &AgentEvent::Normalized(Box::new(NormalizedEvent {
                        scope: request.scope.clone(),
                        change: Change::InteractionReply {
                            id: request_id.into(),
                            reply,
                        },
                    })),
                )
                .context("回答已发送，但未能保存回答记录")?;
        }
        Ok(())
    }
    /// Last projected event for this turn, including changes that keep its row count.
    pub fn turn_revision(&self, run: Uuid) -> Option<i64> {
        self.turn_index.get(&run).map(|entry| entry.last_change)
    }
    pub fn edit_revision(&self, run: Uuid) -> Option<i64> {
        self.turn_index.get(&run).and_then(|entry| entry.last_edit)
    }

    /// Return the first row to replace and the new suffix. A change to a turn can fold
    /// earlier commentary in that turn, but cannot change the rows of a preceding turn.
    pub fn transcript_update(
        &self,
        previous: Option<ViewCursor>,
        rows: &[DisplayRow],
    ) -> (usize, Vec<DisplayRow>) {
        let Some(view) = &self.view else {
            return (0, vec![]);
        };
        let current = view.cursor;
        let start = previous
            .filter(|p| p.session_id == current.session_id && p.sequence <= current.sequence)
            .map_or(0, |p| {
                view.runs
                    .iter()
                    .position(|run| {
                        self.turn_index
                            .get(&run.run_id)
                            .is_none_or(|turn| turn.last_change > p.sequence)
                    })
                    .unwrap_or(view.runs.len())
            });
        if start == view.runs.len() && start > 0 {
            return (rows.len(), vec![]);
        }
        let changed = &view.runs[start..];
        let keep = if start == 0 {
            0
        } else {
            let touched: HashSet<_> = changed.iter().map(|run| run.run_id).collect();
            rows.iter()
                .rposition(|row| !touched.contains(&row.run_id()))
                .map_or(0, |i| i + 1)
        };
        let first = changed
            .iter()
            .map(|r| self.turn_index.get(&r.run_id).map_or(0, |t| t.first_entry))
            .min()
            .unwrap_or(0);
        (
            keep,
            project_display_turns(&self.timeline[first..], changed),
        )
    }

    pub fn tool_elapsed(&self, run: Uuid, index: usize, now: Instant) -> Option<u64> {
        self.tool_times.elapsed(run, index, now)
    }

    pub fn live_tool_group_elapsed(
        &self,
        run: Uuid,
        tools: impl Iterator<Item = usize>,
        now: Instant,
    ) -> Option<u64> {
        self.tool_times.live_group(run, tools, now)
    }

    pub fn reload_selection(&mut self) -> Result<()> {
        let previous = self.view.as_ref().map(|v| v.cursor.session_id);
        self.snapshot = self.repo.snapshot()?;
        self.view = self
            .snapshot
            .active_session
            .map(|id| self.repo.session_view(id))
            .transpose()?;
        let changed = previous != self.snapshot.active_session;
        self.reload_context_snapshot()?;
        if changed {
            self.tool_times = ToolTimes::default();
        }
        let now = Instant::now();
        if let Some(view) = &self.view {
            for run in &view.runs {
                self.tool_times.observe(run, now, changed);
            }
        }
        self.timeline.clear();
        self.turn_index.clear();
        if let Some(view) = &self.view {
            // Snapshots contain text already. Read past changes only to recover
            // interleaving of messages/tools; never replay their deltas on it.
            let mut cursor = ViewCursor {
                session_id: view.cursor.session_id,
                sequence: 0,
            };
            loop {
                let page = self.repo.session_changes(cursor, 1000)?;
                for change in page
                    .changes
                    .iter()
                    .filter(|c| c.sequence <= view.cursor.sequence)
                {
                    index_change(&mut self.timeline, &mut self.turn_index, view, change);
                }
                if !page.has_more || page.next.sequence >= view.cursor.sequence {
                    break;
                }
                cursor = page.next;
            }
        }
        Ok(())
    }
    pub fn refresh(&mut self) -> Result<()> {
        self.snapshot = self.repo.snapshot()?;
        if self.snapshot.active_session != self.view.as_ref().map(|v| v.cursor.session_id) {
            return self.reload_selection();
        }
        if let Some(view) = &mut self.view {
            let mut changes = HashSet::new();
            loop {
                let page = self.repo.session_changes(view.cursor, 1000)?;
                for change in &page.changes {
                    if view.apply(change)? {
                        if matches!(
                            &change.event.change,
                            Change::Tool(_)
                                | Change::Interaction(_)
                                | Change::InteractionResolved { .. }
                                | Change::Settled { .. }
                        ) {
                            changes.insert(change.run_id);
                        }
                        index_change(&mut self.timeline, &mut self.turn_index, view, change);
                    }
                }
                if !page.has_more {
                    break;
                }
            }
            let now = Instant::now();
            for run in changes {
                if let Some(run) = view.runs.iter().rev().find(|r| r.run_id == run) {
                    self.tool_times.observe(run, now, false);
                }
            }
        }
        Ok(())
    }
}
