use gpui_kit::component::FocusableExt;
mod attachments;
mod branch;
mod catalog;
mod composer;
pub(crate) use composer::bind_keys as bind_composer_keys;
mod diff;
mod environment;
mod event_history;
mod header;
mod inspector;
mod interactions;
mod marketplace;
mod outline;
mod palette;
mod panes;
use panes::Panes;
mod side_chat;
mod sidebar;
use sidebar::{SidebarDrawer, SidebarPreferences};
mod followups;
mod overview;
mod prompt_chips;
mod prompt_keys;
mod routines;
mod settings;
mod shortcuts;
mod terminal;
mod tokens;
mod transcript;
mod usage;
mod viewer;
mod workbench;
mod worktree_removal;
use outline::TranscriptScroll;
mod workspace;
mod workspace_search;
use workspace::{Destination, WorkspacePage, WorkspaceState};

use fastvibe_app::{
    composer_keys::{EnterIntent, SendKey},
    controller::Controller,
    presentation::{
        DisplayRow, SessionStatus, active_plan_summary, now_ms, project_display_rows, reasoning,
        reasoning_label, session_status,
    },
};
use fastvibe_core::{
    ReasoningLevel,
    harness::{HarnessId, default_harnesses, registry::HarnessRegistry},
    repository::{ForkLocation, Repository},
    worktree::draft::RemovalReason,
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, InteractiveElementExt as _, Sizable, TitleBar, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
    notification::Notification,
    resizable::{HandleEdge, resize_handle},
    scroll::ScrollableElement,
    spinner::Spinner,
    tooltip::Tooltip,
};
use gpui_kit::{prelude::FluentBuilder, *};
// View metrics use the same logical scale as the rem-based GPUI Kit components.
use crate::layout::{ChatColumn, corner_tools_x, logical_width, ui_px as px};
use fastvibe_app::presentation::TextSize;
use inspector::{InspectorTab, ThemePreference};
use interactions::InteractionForm;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const SIDEBAR_WIDTH: Pixels = px(272.);
const SIDEBAR_MIN_WIDTH: Pixels = px(200.);
const SIDEBAR_MAX_WIDTH: Pixels = px(400.);
const TRAFFIC_LIGHT_ROW_HEIGHT: Pixels = px(36.);
const BRAND_ROW_HEIGHT: Pixels = px(30.);
const MAIN_HEADER_HEIGHT: Pixels = px(38.);
const SIDEBAR_ROW_HEIGHT: Pixels = px(30.);
const SIDEBAR_ICON_SIZE: Pixels = px(16.);
const SIDEBAR_ROW_GAP: Pixels = px(8.);
const DRAWER_WIDTH: Pixels = px(480.);
const WORKSPACE_CONTROLS: &str = "WorkspaceControls";

fn app_icon(path: &'static str) -> Icon {
    Icon::default().path(path)
}

fn sidebar_hover(accent: Hsla) -> Hsla {
    Hsla {
        a: accent.a * 0.55,
        ..accent
    }
}

fn tabular_numbers() -> FontFeatures {
    static FEATURES: std::sync::LazyLock<FontFeatures> =
        std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    FEATURES.clone()
}

fn icon_button(
    id: impl Into<ElementId>,
    path: &'static str,
    glyph: Pixels,
    box_: Pixels,
    tooltip: &'static str,
    disabled: bool,
    cx: &Context<App>,
) -> Stateful<Div> {
    let accent = cx.theme().sidebar_accent;
    let accent_fg = cx.theme().sidebar_accent_foreground;
    let idle_foreground = cx.theme().muted_foreground;
    let tooltip = SharedString::from(tooltip);
    div()
        .id(id)
        .size(box_)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded_md()
        .when(disabled, |button| button.opacity(0.4))
        .when(!disabled, |button| {
            button
                .cursor_pointer()
                .text_color(idle_foreground)
                .hover(move |style| style.bg(accent).text_color(accent_fg))
        })
        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tooltip.clone())).into())
        .child(app_icon(path).size(glyph))
}

fn greeting(sessions: &[fastvibe_core::Session]) -> &'static str {
    use chrono::Timelike as _;
    let latest = sessions
        .iter()
        .filter(|session| session.updated_ms != 0)
        .map(|session| session.updated_ms)
        .max();
    let Some(latest) = latest else {
        return "今天想从哪里开始？";
    };
    if now_ms().saturating_sub(latest) >= Duration::from_secs(7 * 24 * 3600).as_millis() as u64 {
        return "欢迎回来";
    }
    let now_hour = chrono::Local::now().hour();
    match now_hour {
        5..=11 => "早上好",
        12..=17 => "下午好",
        18..=22 => "晚上好",
        _ => "夜深了，想做点什么？",
    }
}

fn relative_time(updated_ms: u64) -> String {
    if updated_ms == 0 {
        return "新会话".into();
    }
    let seconds = now_ms().saturating_sub(updated_ms) / 1000;
    match seconds {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", seconds / 60),
        3600..=86399 => format!("{} 小时前", seconds / 3600),
        86400..=2_678_399 => format!("{} 天前", seconds / 86_400),
        _ => i64::try_from(updated_ms)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .unwrap_or_default(),
    }
}

#[derive(Clone, Copy)]
struct SidebarResize;

impl Render for SidebarResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct App {
    sidebar_pull_requests: sidebar::PullRequestState,
    panes: Panes,
    attachment_imports: attachments::Imports,
    thumbnails: attachments::Thumbnails,
    media_anchors: viewer::Anchors,
    picture_viewer: Option<Entity<viewer::PictureViewer>>,
    active_player: Option<WeakEntity<transcript::playback::MediaView>>,
    video_players: Vec<WeakEntity<transcript::playback::MediaView>>,
    pane_focus: FocusHandle,
    controller: Controller,
    draft: Entity<TextareaState>,
    input_history: Option<composer::InputHistory>,
    suggestions: composer::Suggestions,
    prompt_files: Entity<transcript::ProjectIndex>,
    composer_bounds: std::rc::Rc<std::cell::Cell<composer::ComposerBounds>>,
    draft_chips: composer::DraftChips,
    _draft_observer: Option<Subscription>,
    _draft_edits: Option<Subscription>,
    _draft_subscription: Option<Subscription>,
    sidebar_prefs: SidebarPreferences,
    sidebar_selection: sidebar::Selection,
    sidebar_motion: sidebar::RowMotion,
    pending_archives: Vec<fastvibe_app::controller::PendingArchive>,
    sidebar_drawer: SidebarDrawer,
    sidebar_width_save: Option<Task<()>>,
    page: Option<WorkspacePage>,
    workspace: WorkspaceState,
    navigation: Vec<Destination>,
    navigation_index: usize,
    navigating: bool,
    scroller: Entity<TranscriptScroll>,
    display_cursor: Option<fastvibe_core::repository::ViewCursor>,
    reading_history: outline::ReadingHistory,
    display_rows: Vec<DisplayRow>,
    turn_changes: HashMap<Uuid, transcript::changes::TurnChanges>,
    navigator: outline::Navigator,
    hovered_reply: Option<(Uuid, usize)>,
    reply_fork_errors: HashMap<Uuid, SharedString>,
    dismissed_cache: HashMap<Uuid, u64>,
    passage_reply: transcript::PassageReply,
    side_chat: Option<side_chat::SideChat>,
    expanded_details: HashSet<String>,
    forms: HashMap<(Uuid, String), InteractionForm>,
    renaming: Option<(Uuid, bool)>,
    renaming_header: bool,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    terminal_panes: terminal::SessionTerminals,
    inspector_open: bool,
    inspector_tab: InspectorTab,
    bench: workbench::Workbench,
    event_history: event_history::EventHistory,
    theme_preference: ThemePreference,
    worktree: Option<environment::WorktreeSnapshot>,
    worktree_generation: u64,
    model_list_focus: FocusHandle,
    model_panel: Option<Entity<composer::ModelPanel>>,
    approval_picker: composer::ApprovalPicker,
    add_trigger: FocusHandle,
    add_anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    add_menu: Option<composer::AddMenu>,
    branch_panel: Option<Entity<branch::BranchPanel>>,
    project_panel: Option<Entity<environment::ProjectPanel>>,
    plan_usage: environment::PlanUsage,
    setup: environment::setup::SetupWatch,
    checkout_panel: Option<Entity<environment::checkout::CheckoutPanel>>,
    _ticker: Option<Task<()>>,
}

impl App {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let repo = Repository::open(data_path()).expect("failed to open FastVibe database");
        let mut registry = HarnessRegistry::default();
        for harness in default_harnesses() {
            registry.register(harness).expect("duplicate harness");
        }
        let controller = Controller::new(repo, registry).expect("failed to load FastVibe state");
        let panes = Panes::restore(&controller, window, cx);
        let mut app = Self::build(
            controller,
            panes,
            Default::default(),
            Default::default(),
            window,
            cx,
        );
        app.restore_panes(window, cx);
        app
    }

    fn build(
        controller: Controller,
        panes: Panes,
        terminal_panes: terminal::SessionTerminals,
        attachment_imports: attachments::Imports,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar_prefs = match controller.repo.preference_value("sidebar") {
            Ok(value) => value.unwrap_or_default(),
            Err(error) => {
                window.push_notification(Notification::error(error.to_string()), cx);
                SidebarPreferences::default()
            }
        };
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow_with_height_limit(1, crate::layout::draft_height_limit)
        });
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let rename_subscription = cx.subscribe_in(
            &rename_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
                InputEvent::Blur if this.renaming_header => this.commit_rename(window, cx),
                InputEvent::Blur => this.cancel_rename(cx),
                _ => {}
            },
        );
        let display_rows = project_display_rows(&controller.timeline, controller.view.as_ref());
        let scroller = cx.new(|cx| TranscriptScroll::new(display_rows.len(), cx));
        let navigator =
            outline::Navigator::new(controller.view.as_ref(), &display_rows, window, cx);
        let theme_preference = controller
            .repo
            .preference_value::<ThemePreference>("theme")
            .unwrap_or_else(|e| {
                window.push_notification(Notification::error(e.to_string()), cx);
                None
            })
            .unwrap_or_default();
        if panes.is_host() {
            theme_preference.apply(window, cx);
        }
        let controller_snapshot_project = controller.snapshot.active_project;
        let controller_snapshot_session = controller.snapshot.active_session;
        let display_cursor = controller.view.as_ref().map(|v| v.cursor);
        let serif_welcome = controller
            .repo
            .preference_value("serif_welcome")
            .unwrap_or_default()
            .unwrap_or_default();
        let overview = controller
            .repo
            .preference_value("overview")
            .unwrap_or_else(|error| {
                window.push_notification(Notification::error(error.to_string()), cx);
                None
            })
            .unwrap_or_default();
        let mut this = Self {
            attachment_imports,
            side_chat: None,
            thumbnails: Default::default(),
            media_anchors: Default::default(),
            picture_viewer: None,
            active_player: None,
            video_players: Vec::new(),
            pane_focus: cx.focus_handle(),
            panes,
            controller,
            draft,
            input_history: None,
            suggestions: Default::default(),
            prompt_files: cx.new(|_| Default::default()),
            composer_bounds: Default::default(),
            draft_chips: Default::default(),
            _draft_observer: None,
            _draft_edits: None,
            _draft_subscription: None,
            sidebar_prefs,
            sidebar_selection: Default::default(),
            sidebar_motion: Default::default(),
            pending_archives: Vec::new(),
            sidebar_drawer: SidebarDrawer::new(window, cx),
            sidebar_width_save: None,
            page: None,
            workspace: WorkspaceState {
                overview,
                serif_welcome,
                ..Default::default()
            },
            navigation: vec![Destination::Chat(
                controller_snapshot_project,
                controller_snapshot_session,
            )],
            navigation_index: 0,
            navigating: false,
            scroller,
            display_cursor,
            reading_history: Default::default(),
            display_rows,
            navigator,
            hovered_reply: None,
            reply_fork_errors: HashMap::new(),
            dismissed_cache: HashMap::new(),
            passage_reply: transcript::PassageReply::new(window, cx),
            expanded_details: HashSet::new(),
            turn_changes: HashMap::new(),
            forms: HashMap::new(),
            renaming: None,
            renaming_header: false,
            rename_input,
            _rename_subscription: rename_subscription,
            terminal_panes,
            inspector_open: false,
            inspector_tab: InspectorTab::Files,
            bench: Default::default(),
            event_history: Default::default(),
            theme_preference,
            worktree: None,
            sidebar_pull_requests: Default::default(),
            worktree_generation: 0,
            model_list_focus: cx.focus_handle(),
            model_panel: None,
            approval_picker: composer::ApprovalPicker::new(cx),
            add_trigger: cx.focus_handle(),
            add_anchor: Default::default(),
            add_menu: None,
            branch_panel: None,
            project_panel: None,
            plan_usage: Default::default(),
            setup: Default::default(),
            checkout_panel: None,
            _ticker: None,
        };
        this.bind_draft(window, cx);
        this.refresh_worktree(window, cx);
        cx.observe(&this.panes.pull_requests, |_, _, cx| cx.notify())
            .detach();
        this.observe_pane_focus(window, cx);
        if this.panes.is_host() {
            this.start_routine_timer(window, cx);
            this.warm_conversation_search(cx);
            cx.observe_window_appearance(window, |this, window, cx| {
                this.theme_preference.apply(window, cx)
            })
            .detach();
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.sync_shown_chats(window, cx);
                cx.notify();
            })
            .detach();
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_worktree(window, cx);
                    for peer in this.panes.peers().cloned().collect::<Vec<_>>() {
                        peer.update(cx, |peer, cx| peer.refresh_worktree(window, cx));
                    }
                }
            })
            .detach();
            for harness in this.controller.registry.list() {
                this.refresh_model_catalog(harness.id(), window, cx);
            }
        }
        this
    }

    fn clamp_sidebar_width(&self, width: Pixels, window: &Window) -> Pixels {
        let max = (window.viewport_size().width - px(380.))
            .max(SIDEBAR_MIN_WIDTH)
            .min(SIDEBAR_MAX_WIDTH);
        width.clamp(SIDEBAR_MIN_WIDTH, max)
    }

    fn report(
        &mut self,
        error: impl std::fmt::Display,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.push_notification(Notification::error(error.to_string()), cx);
        cx.notify();
    }

    fn ensure_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.running().is_empty() {
            self._ticker = None;
            return;
        }
        if self._ticker.is_some() {
            return;
        }
        self._ticker = Some(cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = weak
                    .update(cx, |this, cx| {
                        if this.controller.running().is_empty() {
                            this._ticker = None;
                            false
                        } else {
                            this.refresh_live_context(cx);
                            for peer in this.panes.peers() {
                                if peer.read(cx).controller.active_run().is_some() {
                                    peer.update(cx, |_, cx| cx.notify());
                                }
                            }
                            cx.notify();
                            true
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn bind_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_attachment_draft();
        self.approval_picker.close();
        self.add_menu = None;
        self.input_history = None;
        self.suggestions = Default::default();
        let content = self.restored_input(
            self.controller
                .active()
                .map(|s| s.draft.clone())
                .unwrap_or_default(),
        );
        let placeholder = self.draft_placeholder();
        self.draft = cx.new(|cx| {
            let mut draft = TextareaState::new(window, cx)
                .placeholder(placeholder)
                .auto_grow_with_height_limit(1, crate::layout::draft_height_limit);
            draft.set_value(content, window, cx);
            draft
        });
        self._draft_edits = Some(cx.subscribe(
            &self.draft,
            |this, input, event: &gpui_kit::component::input::InputEditsEvent, cx| {
                if this.draft == input {
                    this.draft_chips.input_edits(event);
                    cx.notify();
                }
            },
        ));
        self._draft_observer = Some(cx.observe_in(&self.draft, window, |this, input, w, cx| {
            this.refresh_suggestions(w, cx);
            if this.draft_chips.left_reference(input.read(cx).cursor()) {
                cx.notify();
            }
        }));
        self._draft_subscription = Some(cx.subscribe_in(
            &self.draft,
            window,
            move |this, input, event: &InputEvent, window, cx| {
                if this.draft != *input {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        this.input_history = None;
                        let text = input.read(cx).value().to_string();
                        this.draft_chips.edited(&text);
                        if let Some(id) = this.ensure_composer_session(window, cx) {
                            this.attachment_text_changed(id, &text);
                            if this.controller.active().is_none_or(|s| s.draft != text)
                                && let Err(error) = this.controller.save_draft(id, text)
                            {
                                this.report(error, window, cx);
                            }
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => this.refresh_suggestions(window, cx),
                    _ => {}
                }
                cx.notify();
            },
        ));
    }

    fn remember_selection(&mut self) {
        self.remember_destination(Destination::Chat(
            self.controller.snapshot.active_project,
            self.controller.snapshot.active_session,
        ));
    }

    fn selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_navigator(window, cx);
        self.prompt_files
            .update(cx, |files, _| *files = Default::default());
        self.model_panel = None;
        self.branch_panel = None;
        self.project_panel = None;
        self.checkout_panel = None;
        self.page = None;
        let from_drawer = self.close_sidebar_drawer(false, window, cx);
        self.reveal_selected_sidebar_row(window, cx);
        self.remember_selection();
        self.catalog_changed(window, cx);
        let snapshot = &self.controller.snapshot;
        self.terminal_panes
            .borrow_mut()
            .retain(|id, _| snapshot.sessions.iter().any(|s| s.id == *id));
        self.event_history.changed();
        self.worktree = None;
        self.refresh_worktree(window, cx);
        self.bind_draft(window, cx);
        if from_drawer {
            self.draft.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.sync_rows(cx);
    }

    fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |host, cx| host.navigate(forward, window, cx));
            });
            return;
        }
        let mut index = self.navigation_index;
        loop {
            let next = if forward {
                index.checked_add(1).filter(|i| *i < self.navigation.len())
            } else {
                index.checked_sub(1)
            };
            let Some(next) = next else { break };
            index = next;
            let (project, session) = match self.navigation[index] {
                Destination::Page(page) => {
                    self.navigation_index = index;
                    self.navigating = true;
                    self.open_page(page, window, cx);
                    self.navigating = false;
                    return;
                }
                Destination::Chat(project, session) => (project, session),
            };
            let dest = Destination::Chat(project, session);
            // A history entry can refer to an archived or removed chat.
            if session.is_some_and(|id| {
                !self
                    .controller
                    .snapshot
                    .sessions
                    .iter()
                    .any(|s| s.id == id && !s.archived)
            }) || project.is_some_and(|id| {
                !self
                    .controller
                    .snapshot
                    .projects
                    .iter()
                    .any(|p| p.id == id && !p.archived)
            }) {
                continue;
            }
            self.navigation_index = index;
            self.navigating = true;
            self.enter_panes(window, cx);
            if let Some(id) = session {
                self.open_session_in_workspace(id, window, cx);
            } else if let Some(peer) = self.focused_peer() {
                peer.update(cx, |pane, cx| pane.navigate_to_welcome(project, window, cx));
            } else {
                self.navigate_to_welcome(project, window, cx);
            }
            self.navigating = false;
            debug_assert_eq!(self.navigation.get(self.navigation_index), Some(&dest));
            return;
        }
    }

    fn navigate_to_welcome(
        &mut self,
        project: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = if let Some(id) = project {
            self.controller.select_project(id)
        } else {
            self.controller
                .repo
                .clear_selection()
                .and_then(|()| self.controller.reload_selection())
        };
        match result {
            Ok(()) => self.selection_changed(window, cx),
            Err(e) => self.report(e, window, cx),
        }
    }

    fn new_project_chat(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(peer) = self.focused_peer() {
            self.enter_panes(window, cx);
            peer.update(cx, |peer, cx| peer.new_project_chat(id, window, cx));
            return;
        }
        match self.controller.begin_new_chat_in(Some(id)) {
            Ok(()) => {
                self.selection_changed(window, cx);
                self.draft.update(cx, |s, cx| s.focus(window, cx));
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn sync_rows(&mut self, cx: &mut Context<Self>) {
        if self.display_cursor.map(|cursor| cursor.session_id)
            != self
                .controller
                .view
                .as_ref()
                .map(|view| view.cursor.session_id)
        {
            self.reply_fork_errors.clear();
        }
        let (keep, suffix) = self
            .controller
            .transcript_update(self.display_cursor, &self.display_rows);
        self.update_scroller(keep, suffix, cx);
        self.sync_outline(keep, cx);
        self.prune_forms();
        cx.notify();
    }

    fn pending_count(&self) -> usize {
        self.controller
            .view
            .as_ref()
            .map(|v| {
                v.runs
                    .iter()
                    .map(|r| {
                        r.view
                            .interactions
                            .iter()
                            .filter(|i| i.value.waits_for_user())
                            .count()
                    })
                    .sum::<usize>()
            })
            .unwrap_or(0)
    }

    fn session_row_status(&self, session: &fastvibe_core::Session) -> SessionStatus {
        let run_in_flight = self
            .controller
            .running()
            .values()
            .any(|r| r.session_id == session.id);
        let has_pending =
            self.controller.snapshot.active_session == Some(session.id) && self.pending_count() > 0;
        session_status(session.state, run_in_flight, has_pending)
    }

    fn project_aggregated_status(&self, project_id: Uuid) -> SessionStatus {
        let mut best = SessionStatus::Idle;
        for s in self
            .controller
            .snapshot
            .sessions
            .iter()
            .filter(|s| s.project_id == project_id && !s.archived)
        {
            let st = self.session_row_status(s);
            best = match (best, st) {
                (SessionStatus::WaitingForYou, _) | (_, SessionStatus::WaitingForYou) => {
                    SessionStatus::WaitingForYou
                }
                (SessionStatus::Running, _) | (_, SessionStatus::Running) => SessionStatus::Running,
                (SessionStatus::Failed, _) | (_, SessionStatus::Failed) => SessionStatus::Failed,
                _ => SessionStatus::Idle,
            };
        }
        best
    }

    fn select_session(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.open_session_in_workspace(id, window, cx);
    }

    fn select_local_session(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.controller.select_session(id) {
            Ok(()) => {
                self.selection_changed(window, cx);
                true
            }
            Err(e) => {
                self.report(e, window, cx);
                false
            }
        }
    }

    fn select_project(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(peer) = self.focused_peer() {
            self.enter_panes(window, cx);
            peer.update(cx, |peer, cx| peer.select_project(id, window, cx));
            return;
        }
        match self.controller.select_project(id) {
            Ok(()) => self.selection_changed(window, cx),
            Err(e) => self.report(e, window, cx),
        }
    }

    fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(peer) = self.focused_peer() {
            self.enter_panes(window, cx);
            peer.update(cx, |peer, cx| peer.new_chat(window, cx));
            return;
        }
        match self.controller.begin_new_chat() {
            Ok(()) => {
                self.selection_changed(window, cx);
                self.draft.update(cx, |s, cx| s.focus(window, cx));
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(peer) = self.focused_peer() {
            self.enter_panes(window, cx);
            peer.update(cx, |peer, cx| peer.add_project(window, cx));
            return;
        }
        let from_composer = self.project_panel.take().is_some();
        self.choose_project_folder(from_composer, window, cx);
        cx.notify();
    }

    fn choose_project_folder(
        &mut self,
        for_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.draft.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择项目文件夹".into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        if for_composer {
                            if editor != this.draft {
                                return;
                            }
                            match this.controller.repo.register_project(path) {
                                Ok(id) => this.choose_composer_project(Some(id), window, cx),
                                Err(e) => this.report(e, window, cx),
                            }
                        } else {
                            match this.controller.add_project(path) {
                                Ok(_) => this.selection_changed(window, cx),
                                Err(e) => this.report(e, window, cx),
                            }
                        }
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => this.report(e, window, cx),
                Err(e) => this.report(e, window, cx),
            });
        })
        .detach();
    }

    fn choose(
        &mut self,
        harness: HarnessId,
        model: String,
        effort: ReasoningLevel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ensure_composer_session(window, cx).is_none() {
            return;
        }
        match self.controller.choose(harness, model, effort) {
            Ok(()) => self.catalog_changed(window, cx),
            Err(e) => self.report(e, window, cx),
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.draft.read(cx).value().to_string();
        if self.submit_btw(&prompt, window, cx) {
            return;
        }
        if self.switch_in_progress_here() {
            self.report("正在切换分支，请稍后发送", window, cx);
            return;
        }
        if self.imports_pending() {
            self.wait_for_attachments(&prompt, window, cx);
            return;
        }
        if prompt.trim().is_empty() && !self.has_draft_attachments() {
            return;
        }
        if self.controller.active_run().is_some() {
            self.queue_current(&prompt, window, cx);
            return;
        }
        let Some(id) = self.ensure_composer_session(window, cx) else {
            return;
        };
        if self.controller.preparing_checkout(id) {
            return;
        }
        if self.requires_checkout() {
            self.submit_checkout(id, prompt, window, cx);
            return;
        }
        match self.controller.submit(&prompt) {
            Ok((run_id, receiver)) => {
                self.bind_draft(window, cx);
                self.draft.update(cx, |s, cx| s.focus(window, cx));
                self.sync_rows(cx);
                self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
                self.watch_run(run_id, receiver, window, cx);
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn watch_run(
        &mut self,
        run_id: Uuid,
        receiver: async_channel::Receiver<fastvibe_core::AgentEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_draft_placeholder(window, cx);
        if let Some(host) = self.panes.host() {
            // A run must outlive the pane which started it.
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |host, cx| host.watch_run(run_id, receiver, window, cx));
            });
            return;
        }
        let session = self.controller.running_session(run_id);
        self.reload_pane(window, cx);
        self.refresh_pane_views(session, true, window, cx);
        self.ensure_ticker(window, cx);
        cx.spawn_in(window, async move |weak, cx| {
            let mut settled = false;
            while let Ok(first) = receiver.recv().await {
                let events: Vec<_> = std::iter::once(first)
                    .chain(std::iter::from_fn(|| receiver.try_recv().ok()).take(31))
                    .collect();
                let finished = events
                    .iter()
                    .any(|event| matches!(event, fastvibe_core::AgentEvent::Finished { .. }));
                let pull_request = events.iter().any(|event| {
                    use fastvibe_core::harness::model::{Change, GitEvent};
                    matches!(event, fastvibe_core::AgentEvent::Normalized(event)
                        if matches!(event.change, Change::Git(GitEvent::PullRequest { .. })))
                });
                let changed_refs = events.iter().any(|event| {
                    use fastvibe_core::harness::model::{Change, GitEvent};
                    matches!(event, fastvibe_core::AgentEvent::Normalized(event)
                    if matches!(event.change, Change::Git(
                        GitEvent::Branch { .. } | GitEvent::Commit { .. } | GitEvent::Push { .. }
                    )))
                });
                let result = weak.update_in(cx, |this, window, cx| {
                    this.event_history.changed();
                    let old_hint = this.draft_placeholder();
                    if finished {
                        this.sync_shown_chats(window, cx);
                    }
                    let recorded = this.controller.receive_live_batch(run_id, &events);
                    let can_advance = recorded.is_ok();
                    match recorded {
                        Ok(pages) => {
                            for url in pages {
                                cx.open_url(&url);
                            }
                        }
                        Err(e) => {
                            this.report(e, window, cx);
                            let _ = this.controller.stop(run_id);
                        }
                    }
                    for event in &events {
                        if let fastvibe_core::AgentEvent::SteerResult {
                            outcome: fastvibe_core::harness::SteerOutcome::Rejected(reason),
                            ..
                        } = event
                        {
                            this.report(
                                format!("跟进未发送，消息已保留在队列中。{reason}"),
                                window,
                                cx,
                            );
                        }
                    }
                    if this.controller.running().is_empty() {
                        this._ticker = None;
                    }
                    if finished {
                        this.settle_archive(run_id, window, cx);
                    }
                    if finished
                        && can_advance
                        && let Some(id) = session
                    {
                        this.advance_queue(id, window, cx);
                    }
                    if old_hint != this.draft_placeholder() {
                        this.update_draft_placeholder(window, cx);
                    }
                    if finished {
                        this.refresh_worktree(window, cx);
                    }
                    if finished || pull_request {
                        this.refresh_page_data(cx);
                    }
                    if (changed_refs || pull_request)
                        && let Some(session) = session
                    {
                        this.sidebar_pull_requests.invalidate(session);
                    }
                    if (changed_refs || pull_request)
                        && let Ok(Some(directory)) = this.controller.repo.run_directory(run_id)
                    {
                        this.refresh_branch_activity(&directory, changed_refs, pull_request, cx);
                    }
                    this.refresh_pane_views(session, finished, window, cx);
                    if this.controller.snapshot.active_session == session {
                        this.sync_rows(cx)
                    } else {
                        cx.notify()
                    }
                });
                if result.is_err() {
                    return;
                }
                settled |= finished;
                if events.len() == 32 {
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                }
            }
            if settled {
                return;
            }
            let _ = weak.update_in(cx, |this, window, cx| {
                this.event_history.changed();
                if let Err(e) = this.controller.disconnected(run_id) {
                    this.report(e, window, cx);
                }
                this.settle_archive(run_id, window, cx);
                if this.controller.running().is_empty() {
                    this._ticker = None;
                }
                this.update_draft_placeholder(window, cx);
                this.refresh_pane_views(session, true, window, cx);
                this.sync_rows(cx);
            });
        })
        .detach();
    }

    fn brand_row(cx: &Context<Self>) -> impl IntoElement {
        let logo = if cx.theme().is_dark() {
            "brand/app-icon-dark.png"
        } else {
            "brand/app-icon-light.png"
        };
        let name_foreground = cx.theme().sidebar_foreground;
        div()
            .h(BRAND_ROW_HEIGHT)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px_2()
                    .child(img(logo).size(px(18.)).flex_shrink_0().rounded(px(5.)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_foreground)
                            .child("FastVibe"),
                    ),
            )
    }

    fn traffic_light_row(&self, cx: &Context<Self>) -> TitleBar {
        let can_back = self.navigation_index > 0;
        let can_forward = self.navigation_index + 1 < self.navigation.len();
        TitleBar::new()
            .h(TRAFFIC_LIGHT_ROW_HEIGHT)
            .pl(corner_tools_x())
            .bg(cx.theme().sidebar)
            .border_b_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(
                        icon_button(
                            "collapse-sidebar",
                            "icons/hugeicons/panel-left-close.svg",
                            px(16.),
                            px(28.),
                            "收起侧边栏 (⌘B)",
                            false,
                            cx,
                        )
                        .mr(px(6.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_sidebar_collapsed(true, window, cx);
                        })),
                    )
                    .child(
                        icon_button(
                            "navigation-back",
                            "icons/hugeicons/arrow-left.svg",
                            px(16.),
                            px(28.),
                            "后退",
                            !can_back,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if can_back {
                                    this.navigate(false, window, cx);
                                }
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            "navigation-forward",
                            "icons/hugeicons/arrow-right.svg",
                            px(16.),
                            px(28.),
                            "前进",
                            !can_forward,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if can_forward {
                                    this.navigate(true, window, cx);
                                }
                            },
                        )),
                    ),
            )
    }

    fn begin_rename(
        &mut self,
        id: Uuid,
        project: bool,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_header = false;
        self.renaming = Some((id, project));
        self.rename_input
            .update(cx, |state, cx| state.set_value(current, window, cx));
        let handle = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, project)) = self.renaming else {
            return;
        };
        let name = self.rename_input.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.cancel_rename(cx);
            return;
        }
        match self
            .controller
            .repo
            .rename(id, project, &name)
            .and_then(|_| self.controller.refresh())
        {
            Ok(()) => {
                self.catalog_changed(window, cx);
                self.renaming_header = false;
                self.renaming = None;
                cx.notify();
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.renaming_header = false;
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    fn toggle_pin(&mut self, id: Uuid, pinned: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .controller
            .repo
            .pin_session(id, pinned)
            .and_then(|_| self.controller.refresh())
        {
            Ok(()) => {
                self.catalog_changed(window, cx);
                cx.notify()
            }
            Err(e) => self.report(e, window, cx),
        }
    }

    fn confirm_remove_project(
        &mut self,
        id: Uuid,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("移除项目")
                .child(
                    div()
                        .text_sm()
                        .child(format!("将从列表中移除「{name}」，文件夹本身不会被删除。")),
                )
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("remove-cancel")
                                .focus_ring(false)
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("remove-confirm")
                                .focus_ring(false)
                                .danger()
                                .label("移除")
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        match this
                                            .controller
                                            .repo
                                            .delete(id, true)
                                            .and_then(|_| this.controller.refresh())
                                        {
                                            Ok(()) => {
                                                window.close_dialog(cx);
                                                this.selection_changed(window, cx);
                                            }
                                            Err(e) => this.report(e, window, cx),
                                        }
                                    });
                                }),
                        ),
                )
        });
    }

    fn scroll_to_first_pending(&mut self, cx: &mut Context<Self>) {
        if let Some((index, _, _)) = self.first_waiting() {
            self.scroller
                .update(cx, |s, cx| s.scroll_to_item(index, cx));
        }
    }
}

impl App {
    fn chat_pane(&self, chat_width: Pixels, cx: &mut Context<Self>) -> Div {
        let active = self.controller.active();
        let can_send = !self.switch_in_progress_here()
            && !active.is_some_and(|s| self.controller.preparing_checkout(s.id))
            && self.checkout_name_valid()
            && !self.imports_pending()
            && (self.has_draft_attachments() || !self.draft.read(cx).value().trim().is_empty());
        let running = self
            .controller
            .active_run()
            .map(|(id, r)| (id, r.stopping, r.started_ms));
        let welcome = self.display_rows.is_empty();
        let header = self.chat_header(chat_width, welcome, cx);
        let rail = self.side_layout(chat_width);
        let chat_width = rail
            .filter(|(_, overlay)| !overlay)
            .map_or(chat_width, |(width, _)| chat_width - width);
        let column = if welcome {
            ChatColumn::welcome(chat_width)
        } else {
            ChatColumn::conversation(self.controller.text_size())
        };
        let muted = cx.theme().muted_foreground;

        let gone = self.gone_checkout_bar(cx);
        let setup_line = gone
            .is_none()
            .then(|| {
                self.missing_checkout_line(cx)
                    .or_else(|| self.setup_line(cx))
            })
            .flatten();
        let composer = gone.map_or_else(
            || {
                self.composer(
                    column.content_width(chat_width),
                    welcome,
                    can_send,
                    running,
                    cx,
                )
                .into_any_element()
            },
            |notice| {
                div()
                    .w_full()
                    .relative()
                    .children(self.queue_tray(cx))
                    .child(notice)
                    .into_any_element()
            },
        );
        let mut main = div().flex_1().min_w_0().min_h_0().flex().flex_col();
        if welcome {
            let narrow = chat_width <= px(600.);
            let recent = self.recent_sessions_footer(cx);
            main = main.child(
                div()
                    .id("welcome-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .min_h_full()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .pt(px(if narrow { 56. } else { 64. }))
                            .pb(px(if narrow { 40. } else { 64. }) + MAIN_HEADER_HEIGHT)
                            .px(column.gutter)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(column.max_width)
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_center()
                                            .when(self.workspace.serif_welcome, |v| {
                                                v.font_family("Source Serif 4")
                                            })
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(if narrow { 23. } else { 28. }))
                                            .line_height(px(if narrow { 29. } else { 34. }))
                                            .child(greeting(&self.controller.snapshot.sessions)),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .mt(px(if narrow { 22. } else { 30. }))
                                            .children(setup_line)
                                            .child(composer)
                                            .children(self.checkout_note(cx)),
                                    )
                                    .child(recent),
                            ),
                    ),
            );
        } else {
            main = main.child(self.transcript_surface(cx)).child(
                column.wrap().pb(px(8.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .children(setup_line)
                        .child(composer),
                ),
            );
        }

        if let Some(pane) = active.and_then(|s| self.present_terminal(s.id, cx)) {
            main = main.child(pane);
        }

        if let Some(s) = active
            && let Some(error) = self.controller.catalog_errors().get(&s.harness)
        {
            main = main.child(
                column
                    .wrap()
                    .pb_2()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("模型列表刷新失败，可使用默认模型：{error}")),
            );
        }

        let main = self.passage_controls(self.composer_drop_target(main, cx), cx);
        let mut body = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(main);
        if let Some((width, overlay)) = rail {
            if overlay {
                body = body.child(
                    div()
                        .id("side-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(cx.theme().foreground.opacity(0.09))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|a, _, w, cx| {
                                a.close_side(w, cx);
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            body = body.child(self.side_rail(width, overlay, cx));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(body)
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_plan_selection();
        self.sync_draft_references(window, cx);
        self.sync_setup_watch(window, cx);
        self.sync_suggestion_source(window, cx);
        if self.is_guest() {
            return self.pane_sheet(self.panes.width(), cx).into_any_element();
        }
        let is_macos = cfg!(target_os = "macos");
        let front = self
            .page
            .is_none()
            .then(|| self.focused_session(cx))
            .flatten();
        self.sidebar_selection
            .sync(front, &self.controller.snapshot);
        self.sync_sidebar_layout(window, cx);
        let sidebar_visible = !self.sidebar_has_corner();
        let sidebar_width = self.clamp_sidebar_width(px(self.sidebar_prefs.width), window);
        let pane_width = window.viewport_size().width
            - if sidebar_visible {
                sidebar_width
            } else {
                px(0.)
            };
        let pane_height = window.viewport_size().height
            - if is_macos {
                px(0.)
            } else {
                gpui_kit::component::TITLE_BAR_HEIGHT
            };
        self.sync_overview(cx);
        let content = match self.page {
            Some(page) => self.workspace_page(page, pane_width, cx).into_any_element(),
            None => self
                .split_workspace(pane_width, pane_height, window, cx)
                .into_any_element(),
        };

        self.sync_shown_chats(window, cx);
        div()
            .id("app-root")
            .size_full()
            .text_size(px(13.))
            .flex()
            .flex_col()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.picture_viewer.is_some() {
                    return;
                }
                if this.handle_extra_shortcuts(event, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let k = &event.keystroke;
                let primary = if cfg!(target_os = "macos") {
                    k.modifiers.platform && !k.modifiers.control
                } else {
                    k.modifiers.control && !k.modifiers.platform
                };
                if k.key == "j"
                    && primary
                    && !k.modifiers.alt
                    && !k.modifiers.shift
                    && this.page.is_none()
                    && !window.has_active_dialog(cx)
                {
                    if let Some(peer) = this.focused_peer() {
                        peer.update(cx, |p, cx| p.toggle_side(window, cx));
                    } else {
                        this.toggle_side(window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if k.key == "f"
                    && primary
                    && !k.modifiers.alt
                    && !k.modifiers.shift
                    && this.page.is_none()
                    && !window.has_active_dialog(cx)
                {
                    let opened = if let Some(peer) = this.focused_peer() {
                        peer.update(cx, |app, cx| app.open_find(window, cx))
                    } else {
                        this.open_find(window, cx)
                    };
                    if opened {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.picture_viewer.is_some() || window.has_active_dialog(cx) {
                    return;
                }
                let k = &event.keystroke;
                let primary = if cfg!(target_os = "macos") {
                    k.modifiers.platform && !k.modifiers.control
                } else {
                    k.modifiers.control && !k.modifiers.platform
                };
                let plain_primary = primary && !k.modifiers.alt && !k.modifiers.shift;
                let handled = if k.key == "`"
                    && k.modifiers.control
                    && !k.modifiers.alt
                    && !k.modifiers.platform
                    && !k.modifiers.shift
                {
                    this.toggle_workspace_terminal(window, cx)
                } else if plain_primary {
                    match k.key.as_str() {
                        "k" => {
                            this.open_workspace_search(window, cx);
                            true
                        }
                        "n" => {
                            this.new_chat(window, cx);
                            true
                        }
                        "b" => {
                            let expanded = !this.sidebar_has_corner() || this.sidebar_drawer.open;
                            this.set_sidebar_collapsed(expanded, window, cx);
                            true
                        }
                        "u" if this.page.is_none() => {
                            if let Some(peer) = this.focused_peer() {
                                peer.update(cx, |peer, cx| {
                                    peer.choose_attachment_files(window, cx)
                                });
                            } else {
                                this.choose_attachment_files(window, cx);
                            }
                            true
                        }
                        "w" => this.close_workspace_item(window, cx),
                        "enter" if this.page.is_none() => this.permission_key(event, window, cx),
                        digit => digit
                            .parse::<usize>()
                            .ok()
                            .filter(|n| (1..=9).contains(n))
                            .is_some_and(|n| this.focus_number(n, window, cx)),
                    }
                } else if this.sidebar_drawer.open {
                    if !k.modifiers.modified() && k.key == "escape" {
                        if this.renaming.is_some() {
                            this.cancel_rename(cx)
                        } else {
                            this.close_sidebar_drawer(true, window, cx);
                        }
                        true
                    } else {
                        false
                    }
                } else if !k.modifiers.modified() && k.key == "escape" && this.renaming.is_some() {
                    this.cancel_rename(cx);
                    true
                } else if this.page.is_none() {
                    this.permission_key(event, window, cx)
                } else {
                    false
                };
                if handled {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .when(!is_macos, |v| v.child(TitleBar::new().child("FastVibe")))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<SidebarResize>, window, cx| {
                            let next = this.clamp_sidebar_width(event.event.position.x, window);
                            this.set_sidebar_width(next, window, cx);
                        },
                    ))
                    .when(sidebar_visible, |v| {
                        v.child(self.sidebar(is_macos, sidebar_width, window, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .bg(cx.theme().background)
                            .flex()
                            .child(content),
                    )
                    .relative()
                    .when(self.sidebar_drawer.visible(), |root| {
                        root.child(self.drawer_overlay(is_macos, window, cx))
                    })
                    .when_some(self.picture_viewer.clone(), |root, viewer| {
                        root.child(viewer)
                    }),
            )
            .into_any_element()
    }
}

fn data_path() -> PathBuf {
    std::env::var_os("FASTVIBE_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()))
                .join(".fastvibe-app")
        })
        .join("fastvibe.db")
}
