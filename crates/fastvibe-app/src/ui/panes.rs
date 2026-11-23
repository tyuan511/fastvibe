//! One window owns the layout and the run receivers. Each chat surface owns its
//! own draft editor, scroller, dialogs and cursor into the shared repository.
use super::*;
use fastvibe_app::pane_layout::{Divider, DragTarget, DropHit, PaneLayout, SplitAxis, SplitSide};
mod git;
mod pull_requests;
pub(super) use pull_requests::PullRequests;

#[derive(Clone, Copy, Default, PartialEq)]
struct Placement {
    width: Pixels,
    height: Pixels,
    corner: bool,
    split: bool,
    focused: bool,
    horizontal: bool,
    vertical: bool,
    back: bool,
    forward: bool,
}

pub(super) struct Panes {
    pub pull_requests: Entity<PullRequests>,
    owner: Option<WeakEntity<App>>,
    slot: Uuid,
    placement: Placement,
    workspace: Option<Box<PaneWorkspace>>,
}
struct PaneWorkspace {
    layout: PaneLayout,
    peers: HashMap<Uuid, Entity<App>>,
    visible: Vec<Uuid>,
    git_watches: HashMap<environment::GitWatchTarget, Task<()>>,
    width: f32,
    height: f32,
    save_resize: Option<Task<()>>,
    drag_origin: Point<Pixels>,
    preview: Option<DropHit>,
}
impl Panes {
    pub(super) fn restore(controller: &Controller, w: &mut Window, cx: &mut Context<App>) -> Self {
        let layout = controller
            .repo
            .preference_value("pane_layout")
            .unwrap_or_else(|e| {
                w.push_notification(Notification::error(e.to_string()), cx);
                None
            })
            .unwrap_or_default();
        Self {
            pull_requests: cx.new(|cx| {
                cx.on_release(PullRequests::release_avatars).detach();
                PullRequests::default()
            }),
            owner: None,
            slot: Uuid::nil(),
            placement: Default::default(),
            workspace: Some(Box::new(PaneWorkspace {
                layout,
                peers: HashMap::new(),
                visible: vec![],
                git_watches: HashMap::new(),
                width: 0.,
                height: 0.,
                save_resize: None,
                drag_origin: Default::default(),
                preview: None,
            })),
        }
    }
    fn guest(id: Uuid, owner: WeakEntity<App>, pull_requests: Entity<PullRequests>) -> Self {
        Self {
            pull_requests,
            owner: Some(owner),
            slot: id,
            placement: Default::default(),
            workspace: None,
        }
    }
    pub(super) fn is_host(&self) -> bool {
        self.workspace.is_some()
    }
    pub(super) fn host(&self) -> Option<WeakEntity<App>> {
        self.owner.clone()
    }
    pub(super) fn width(&self) -> Pixels {
        self.placement.width
    }
    pub(super) fn peers(&self) -> impl Iterator<Item = &Entity<App>> {
        self.workspace.iter().flat_map(|s| s.peers.values())
    }
}
#[derive(Clone, Copy)]
struct DragDivider(Divider);
impl Render for DragDivider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
pub(super) enum PaneDrag {
    Pane(Uuid, String),
    Session(Uuid, String),
}

impl Render for PaneDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self {
            Self::Pane(_, title) | Self::Session(_, title) => title,
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .max_w(px(240.))
            .px(px(10.))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .shadow_sm()
            .child(app_icon("icons/hugeicons/split-right.svg").size(px(14.)))
            .child(div().truncate().text_size(px(13.)).child(title.clone()))
    }
}
impl App {
    pub(super) fn pane_slot(&self) -> Uuid {
        self.panes.slot
    }
    pub(super) fn pane_height(&self) -> Pixels {
        self.panes.placement.height
    }
    pub(super) fn history_buttons(&self) -> (bool, bool) {
        if self.is_guest() {
            (self.panes.placement.back, self.panes.placement.forward)
        } else {
            (
                self.navigation_index > 0,
                self.navigation_index + 1 < self.navigation.len(),
            )
        }
    }
    pub(super) fn is_guest(&self) -> bool {
        !self.panes.is_host()
    }
    pub(super) fn has_split_panes(&self) -> bool {
        self.panes
            .workspace
            .as_ref()
            .map_or(self.panes.placement.split, |ws| ws.layout.slots().len() > 1)
    }
    pub(super) fn split_anchor(&self, sidebar_session: Option<Uuid>) -> Uuid {
        if sidebar_session.is_some()
            && let Some(ws) = &self.panes.workspace
        {
            ws.layout.focused()
        } else {
            self.panes.slot
        }
    }
    pub(super) fn can_split(&self, slot: Uuid, side: SplitSide) -> bool {
        if let Some(ws) = &self.panes.workspace {
            return ws.layout.can_split(slot, side, ws.width, ws.height).is_ok();
        }
        match side {
            SplitSide::Left | SplitSide::Right => self.panes.placement.horizontal,
            _ => self.panes.placement.vertical,
        }
    }
    pub(super) fn pane_has_corner(&self) -> bool {
        self.panes.placement.corner
    }
    pub(super) fn focused_peer(&self) -> Option<Entity<Self>> {
        self.panes
            .workspace
            .as_ref()
            .and_then(|ws| ws.peers.get(&ws.layout.focused()).cloned())
    }
    pub(super) fn focused_session(&self, cx: &Context<Self>) -> Option<Uuid> {
        match self.focused_peer() {
            Some(p) => p.read(cx).controller.snapshot.active_session,
            None => self.controller.snapshot.active_session,
        }
    }
    fn slot_for_session(&self, id: Uuid, cx: &Context<Self>) -> Option<Uuid> {
        let ws = self.panes.workspace.as_ref()?;
        ws.layout.slots().into_iter().find(|slot| {
            if slot.is_nil() {
                self.controller.snapshot.active_session == Some(id)
            } else {
                ws.peers.get(slot).is_some_and(|pane| {
                    pane.read(cx).controller.snapshot.active_session == Some(id)
                })
            }
        })
    }
    pub(super) fn session_in_panes(&self, id: Uuid, cx: &Context<Self>) -> bool {
        self.slot_for_session(id, cx).is_some()
    }
    /// Report the panes actually on screen, rather than every slot retained by the layout.
    pub(super) fn sync_shown_chats(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = &self.panes.workspace else {
            return;
        };
        let mut shown = Vec::new();
        let mut git_targets = HashSet::new();
        let mut requests = HashMap::new();
        if self.page.is_none() && w.is_visible() {
            for slot in &ws.visible {
                let pane = if slot.is_nil() {
                    &*self
                } else if let Some(peer) = ws.peers.get(slot) {
                    peer.read(cx)
                } else {
                    continue;
                };
                shown.extend(pane.controller.snapshot.active_session);
                git_targets.extend(pane.worktree_watch_target().cloned());
                if let Some(repo) = pane.current_worktree()
                    && let Some(target) = pane.pull_request_target()
                {
                    requests.insert(target.clone(), pull_requests::Revision::from(repo));
                }
            }
        }
        self.sync_git_watches(git_targets, w, cx);
        self.panes
            .pull_requests
            .update(cx, |store, cx| store.show(requests, cx));
        if let Err(error) = self.controller.show_sessions(shown) {
            self.report(error, w, cx);
        }
    }

    pub(super) fn restore_panes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let slots = self.panes.workspace.as_ref().unwrap().layout.slots();
        for slot in slots.into_iter().filter(|id| !id.is_nil()) {
            match self.controller.for_pane(slot) {
                Ok(controller) => {
                    let peer = self.build_peer(controller, slot, w, cx);
                    self.panes
                        .workspace
                        .as_mut()
                        .unwrap()
                        .peers
                        .insert(slot, peer);
                }
                Err(e) => {
                    self.report(e, w, cx);
                    let ws = self.panes.workspace.as_mut().unwrap();
                    if !ws.layout.close(slot) {
                        ws.layout = PaneLayout::default();
                    }
                }
            }
        }
    }
    fn build_peer(
        &self,
        controller: Controller,
        slot: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Self> {
        let owner = cx.weak_entity();
        cx.new(|cx| {
            let mut peer = Self::build(
                controller,
                Panes::guest(slot, owner, self.panes.pull_requests.clone()),
                self.terminal_panes.clone(),
                self.attachment_imports.clone(),
                w,
                cx,
            );
            peer.reading_history = self.reading_history.clone();
            peer.sidebar_drawer.opener = self.sidebar_drawer.opener.clone();
            peer
        })
    }
    pub(super) fn observe_pane_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        let handle = self.pane_focus.clone();
        cx.on_focus_in(&handle, w, move |this, w, cx| {
            let slot = this.panes.slot;
            if let Some(host) = this.panes.host() {
                w.defer(cx, move |w, cx| {
                    let _ = host.update(cx, |host, cx| host.focus_slot_if_inside(slot, w, cx));
                });
            } else if this.page.is_none() {
                this.focus_slot(slot, false, w, cx);
            }
        })
        .detach();
    }
    fn focus_slot_if_inside(&mut self, slot: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .panes
            .workspace
            .as_ref()
            .and_then(|s| s.peers.get(&slot))
            .is_some_and(|p| p.read(cx).pane_focus.contains_focused(w, cx));
        if focused && self.page.is_none() {
            self.focus_slot(slot, false, w, cx);
        }
    }
    pub(super) fn enter_panes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_sidebar_drawer(false, w, cx);
        if self.page.take().is_some() {
            self.sync_outline(0, cx);
        }
        cx.notify();
    }
    pub(super) fn record_workspace_chat(&mut self, cx: &Context<Self>) {
        if self.page.is_some() {
            return;
        }
        let selection = self
            .focused_peer()
            .map(|peer| {
                let view = &peer.read(cx).controller.snapshot;
                Destination::Chat(view.active_project, view.active_session)
            })
            .unwrap_or_else(|| {
                Destination::Chat(
                    self.controller.snapshot.active_project,
                    self.controller.snapshot.active_session,
                )
            });
        self.remember_destination(selection);
    }
    fn save_layout(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws) = &self.panes.workspace
            && let Err(e) = self
                .controller
                .repo
                .set_preference_value("pane_layout", &ws.layout)
        {
            self.report(e, w, cx)
        }
    }
    fn focus_slot(
        &mut self,
        id: Uuid,
        keyboard_focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.panes.workspace.as_mut() else {
            return;
        };
        if !ws.layout.slots().contains(&id) {
            return;
        }
        let changed = ws.layout.focused() != id;
        ws.layout.focus(id);
        if keyboard_focus {
            let focus = if id.is_nil() {
                Some(self.draft.read(cx).focus_handle(cx))
            } else {
                ws.peers
                    .get(&id)
                    .map(|p| p.read(cx).draft.read(cx).focus_handle(cx))
            };
            if let Some(focus) = focus {
                focus.focus(w, cx);
            }
        }
        if changed {
            self.record_workspace_chat(cx);
            self.reveal_selected_sidebar_row(w, cx);
            self.save_layout(w, cx);
            cx.notify();
        }
    }
    pub(super) fn focus_number(
        &mut self,
        number: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page.is_some() {
            return false;
        }
        let Some(slot) = self
            .panes
            .workspace
            .as_ref()
            .and_then(|ws| ws.layout.slots().get(number - 1).copied())
        else {
            return false;
        };
        self.close_sidebar_drawer(false, w, cx);
        self.focus_slot(slot, true, w, cx);
        true
    }

    pub(super) fn toggle_workspace_terminal(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page.is_some() {
            return false;
        }
        if let Some(peer) = self.focused_peer() {
            return peer.update(cx, |peer, cx| peer.toggle_workspace_terminal(w, cx));
        }
        if self.display_rows.is_empty() {
            return false;
        }
        self.toggle_terminal(w, cx);
        true
    }
    pub(super) fn close_workspace_item(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page.is_some() {
            return false;
        }
        if self.close_focused_terminal(w, cx) {
            return true;
        }
        if self.has_split_panes() {
            let slot = self.panes.workspace.as_ref().unwrap().layout.focused();
            self.close_slot(slot, w, cx);
            return true;
        }
        if let Some(peer) = self.focused_peer() {
            return peer.update(cx, |peer, cx| peer.close_workspace_item(w, cx));
        }
        if let Some(session) = self.controller.active() {
            let id = session.project_id;
            self.select_project(id, w, cx);
            return true;
        }
        false
    }
    pub(super) fn permission_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(peer) = self.focused_peer() {
            return peer.update(cx, |peer, cx| peer.permission_key(event, w, cx));
        }
        let k = &event.keystroke;
        if event.is_held
            || !self.pane_focus.contains_focused(w, cx)
            || self.renaming.is_some()
            || self.composer_has_input(cx)
            || w.context_stack().iter().any(|ctx| {
                ctx.contains(WORKSPACE_CONTROLS)
                    || ctx.contains("PopupMenu")
                    || ctx.contains("Input")
                    || ctx.contains("EmbeddedTerminal")
            })
        {
            return false;
        }
        let Some(key) = interactions::CardKey::from_stroke(k) else {
            return false;
        };
        self.press_waiting(key, w, cx)
    }
    pub(super) fn request_split(
        &mut self,
        target: Uuid,
        side: SplitSide,
        session: Option<Uuid>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |host, cx| {
                    host.request_split(target, side, session, w, cx)
                });
            });
            return;
        }
        self.enter_panes(w, cx);
        if let Some(slot) = session.and_then(|id| self.slot_for_session(id, cx)) {
            self.focus_slot(slot, true, w, cx);
            return;
        }
        let ws = self.panes.workspace.as_ref().unwrap();
        let new_id = Uuid::new_v4();
        let mut layout = ws.layout.clone();
        if let Err(error) = layout.split(target, new_id, side, ws.width, ws.height) {
            self.report(error, w, cx);
            return;
        }
        let source = ws
            .peers
            .get(&target)
            .map(|p| &p.read(cx).controller)
            .unwrap_or(&self.controller);
        let result = source.for_pane(new_id).and_then(|mut controller| {
            if let Some(id) = session {
                controller.select_session(id)?
            } else if let Some(project) = source.snapshot.active_project {
                controller.select_project(project)?
            } else {
                controller.repo.clear_selection()?;
                controller.reload_selection()?;
            }
            Ok(controller)
        });
        let controller = match result {
            Ok(c) => c,
            Err(e) => {
                let _ = self.controller.forget_pane(new_id);
                self.report(e, w, cx);
                return;
            }
        };
        if let Err(error) = self
            .controller
            .repo
            .set_preference_value("pane_layout", &layout)
        {
            let _ = self.controller.forget_pane(new_id);
            self.report(error, w, cx);
            return;
        }
        let peer = self.build_peer(controller, new_id, w, cx);
        let ws = self.panes.workspace.as_mut().unwrap();
        ws.layout = layout;
        ws.peers.insert(new_id, peer);
        self.focus_slot(new_id, true, w, cx);
        self.record_workspace_chat(cx);
        self.reveal_selected_sidebar_row(w, cx);
        cx.notify()
    }
    pub(super) fn close_own_pane(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let slot = self.panes.slot;
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |host, cx| host.close_slot(slot, w, cx));
            });
        } else {
            self.close_slot(slot, w, cx);
        }
    }
    fn close_slot(&mut self, slot: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let ws = self.panes.workspace.as_mut().unwrap();
        let mut layout = ws.layout.clone();
        if !layout.close(slot) {
            return;
        }
        if let Err(error) = self
            .controller
            .repo
            .set_preference_value("pane_layout", &layout)
        {
            self.report(error, w, cx);
            return;
        }
        let focus = layout.focused();
        ws.layout = layout;
        if let Some(peer) = ws.peers.remove(&slot) {
            peer.update(cx, |p, cx| p.remember_reading_place(cx));
        } else if slot.is_nil() {
            self.remember_reading_place(cx);
        }
        if !slot.is_nil()
            && let Err(error) = self.controller.forget_pane(slot)
        {
            self.report(error, w, cx)
        }
        self.focus_slot(focus, true, w, cx);
        self.record_workspace_chat(cx);
        self.reveal_selected_sidebar_row(w, cx);
        cx.notify()
    }
    pub(super) fn open_session_in_workspace(
        &mut self,
        id: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            let slot = self.panes.slot;
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |host, cx| {
                    host.focus_slot(slot, false, w, cx);
                    host.open_session_in_workspace(id, w, cx)
                });
            });
            return;
        }
        let opening_from_page = self.page.is_some() && !self.navigating;
        self.enter_panes(w, cx);
        if let Some(slot) = self.slot_for_session(id, cx) {
            if opening_from_page {
                let scroller = self
                    .panes
                    .workspace
                    .as_ref()
                    .and_then(|ws| ws.peers.get(&slot))
                    .map_or_else(|| self.scroller.clone(), |p| p.read(cx).scroller.clone());
                scroller.update(cx, |s, cx| s.scroll_to_end(cx));
            }
            self.focus_slot(slot, true, w, cx);
        } else if let Some(peer) = self.focused_peer() {
            let navigating = self.navigating;
            peer.update(cx, |peer, cx| {
                peer.navigating = navigating;
                peer.select_local_session(id, w, cx);
                peer.navigating = false;
            });
        } else {
            self.select_local_session(id, w, cx);
        }
    }
    pub(super) fn catalog_changed(&mut self, w: &Window, cx: &mut Context<Self>) {
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |host, cx| host.refresh_workspace_catalog(w, cx));
            });
        } else if self.has_split_panes() {
            cx.defer_in(w, |host, w, cx| host.refresh_workspace_catalog(w, cx))
        }
    }
    fn refresh_workspace_catalog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reload_pane(w, cx);
        self.refresh_pane_views(None, true, w, cx);
        self.reveal_selected_sidebar_row(w, cx);
        self.record_workspace_chat(cx);
        cx.notify();
    }
    pub(super) fn reload_pane(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let old_hint = self.draft_placeholder();
        // An editor may have an input change waiting to be saved when its peer refreshes.
        let draft_synced = self
            .controller
            .active()
            .is_some_and(|s| self.draft.read(cx).value().as_ref() == s.draft);
        let previous = self.controller.snapshot.active_session;
        let project = self.controller.snapshot.active_project;
        let old_cwd = self.working_directory().map(Path::to_owned);
        let attachment_ids = |s: &fastvibe_core::Session| {
            s.draft_attachments.iter().map(|a| a.id).collect::<Vec<_>>()
        };
        let old_attachments = self.controller.active().map(attachment_ids);
        if let Err(e) = self.controller.refresh() {
            self.report(e, w, cx);
            return;
        }
        if previous != self.controller.snapshot.active_session
            || project != self.controller.snapshot.active_project
        {
            self.model_panel = None;
            self.branch_panel = None;
            self.project_panel = None;
            self.checkout_panel = None;
            self.bind_draft(w, cx);
            self.refresh_worktree(w, cx);
            self.event_history.changed();
            self.reset_navigator(w, cx);
        } else {
            if old_cwd.as_deref() != self.working_directory() {
                self.worktree = None;
                self.checkout_panel = None;
                self.branch_panel = None;
                self.refresh_worktree(w, cx);
            }
            if self.controller.active().map(attachment_ids) != old_attachments {
                self.draft_chips.invalidate();
            }
            if old_hint != self.draft_placeholder() {
                self.update_draft_placeholder(w, cx);
            }
            if let (Some(history), Some(session)) =
                (&mut self.input_history, self.controller.active())
            {
                history.refresh_draft(&session.draft);
            } else if draft_synced
                && let Some(session) = self.controller.active()
                && self.draft.read(cx).value().as_ref() != session.draft
            {
                let content = self.restored_input(session.draft.clone());
                self.draft.update(cx, |d, cx| d.set_value(content, w, cx));
            }
        }
        self.sync_rows(cx);
    }
    pub(super) fn refresh_pane_views(
        &mut self,
        session: Option<Uuid>,
        all: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for peer in self.panes.peers().cloned().collect::<Vec<_>>() {
            if all
                || session.is_some() && peer.read(cx).controller.snapshot.active_session == session
            {
                peer.update(cx, |peer, cx| {
                    peer.reload_pane(w, cx);
                    peer.event_history.changed();
                    if all
                        && session.is_some()
                        && session == peer.controller.snapshot.active_session
                    {
                        peer.refresh_worktree(w, cx);
                    }
                });
            }
        }
    }
    pub(super) fn pane_sheet(&mut self, width: Pixels, cx: &mut Context<Self>) -> Div {
        self.sync_workbench(cx);
        self.load_draft_thumbnails(cx);
        if self.inspector_open
            && self.inspector_tab == InspectorTab::Activity
            && let Some(id) = self.controller.snapshot.active_session
        {
            self.event_history.load(&self.controller.repo, id)
        }
        let show = self.inspector_open && self.controller.active().is_some();
        let overlay = show && width < px(780.);
        let drawer_width = if overlay {
            DRAWER_WIDTH.min(width)
        } else {
            (width - px(420.)).max(px(360.)).min(DRAWER_WIDTH)
        };
        let chat_width = if show && !overlay {
            width - drawer_width
        } else {
            width
        };
        let mut sheet = div()
            .track_focus(&self.pane_focus)
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .flex()
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(self.chat_pane(chat_width, cx));
        if show {
            let drawer = self.inspector_drawer(drawer_width, cx);
            sheet = if overlay {
                sheet.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .occlude()
                        .child(drawer),
                )
            } else {
                sheet.child(drawer)
            };
        }
        sheet
    }
    pub(super) fn split_workspace(
        &mut self,
        width: Pixels,
        height: Pixels,
        _w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let width = logical_width(width).max(1.);
        let height = logical_width(height).max(1.);
        let hidden_sidebar = self.sidebar_has_corner();
        let (back, forward) = self.history_buttons();
        let ws = self.panes.workspace.as_mut().unwrap();
        ws.width = width;
        ws.height = height;
        if !cx.has_active_drag() {
            ws.preview = None;
        }
        let preview = ws.preview;
        let geometry = ws.layout.geometry(width, height, &ws.visible);
        ws.visible = geometry.panes.iter().map(|(id, _)| *id).collect();
        let layout = ws.layout.clone();
        let focused = layout.focused();
        let split = layout.slots().len() > 1;
        let mut surface = div()
            .id("split-workspace")
            .size_full()
            .relative()
            .overflow_hidden()
            .on_drag_move(cx.listener(|host, e: &DragMoveEvent<DragDivider>, w, cx| {
                host.drag_divider(e, w, cx)
            }))
            .on_drag_move(cx.listener(|host, e: &DragMoveEvent<PaneDrag>, _, cx| {
                let source = host.drag_source(e.drag(cx), cx);
                let ws = host.panes.workspace.as_mut().unwrap();
                ws.drag_origin = e.bounds.origin;
                let hit = ws.hit(e.event.position, source);
                if hit != ws.preview {
                    ws.preview = hit;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|host, drag: &PaneDrag, w, cx| host.drop_pane(drag, w, cx)));
        for (slot, rect) in geometry.panes {
            let placement = Placement {
                back,
                forward,
                width: px(rect.width),
                height: px(rect.height),
                split,
                focused: slot == focused,
                corner: hidden_sidebar && rect.x == 0. && rect.y == 0.,
                horizontal: layout
                    .can_split(slot, SplitSide::Right, width, height)
                    .is_ok(),
                vertical: layout
                    .can_split(slot, SplitSide::Below, width, height)
                    .is_ok(),
            };
            let view = if slot.is_nil() {
                self.panes.placement = placement;
                self.pane_sheet(placement.width, cx).into_any_element()
            } else if let Some(peer) = self
                .panes
                .workspace
                .as_ref()
                .unwrap()
                .peers
                .get(&slot)
                .cloned()
            {
                if peer.read(cx).panes.placement != placement {
                    peer.update(cx, |peer, cx| {
                        peer.panes.placement = placement;
                        cx.notify()
                    });
                }
                peer.into_any_element()
            } else {
                div().child("此窗格无法载入").into_any_element()
            };
            // Namespacing the root sheet and each guest keeps repeated controls independent.
            surface = surface.child(
                div()
                    .id(SharedString::from(format!("slot-{slot}")))
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.width))
                    .h(px(rect.height))
                    .capture_any_mouse_down(
                        cx.listener(move |host, _, w, cx| host.focus_slot(slot, false, w, cx)),
                    )
                    .child(view),
            );
        }
        for divider in geometry.dividers {
            let rect = divider.rect;
            let line = || div().flex_none().bg(cx.theme().border);
            surface = surface.child(
                div()
                    .id(SharedString::from(format!(
                        "divider-{}-{}",
                        divider.before, divider.after
                    )))
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.width))
                    .h(px(rect.height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(divider.axis == SplitAxis::Horizontal, |d| {
                        d.cursor_col_resize().child(line().w(px(1.)).h_full())
                    })
                    .when(divider.axis == SplitAxis::Vertical, |d| {
                        d.cursor_row_resize().child(line().h(px(1.)).w_full())
                    })
                    .on_drag(DragDivider(divider), |d, _, _, cx| cx.new(|_| *d)),
            );
        }
        if let Some(hit) = preview {
            let r = hit.rect;
            surface = surface.child(
                div()
                    .id("pane-drop-target")
                    .absolute()
                    .left(px(r.x))
                    .top(px(r.y))
                    .w(px(r.width))
                    .h(px(r.height))
                    .occlude()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(cx.theme().ring)
                    .bg(palette::tint(cx.theme().ring, 0.14))
                    .on_drop(
                        cx.listener(|host, drag: &PaneDrag, w, cx| host.drop_pane(drag, w, cx)),
                    ),
            );
        }
        surface
    }
    fn drag_source(&self, drag: &PaneDrag, cx: &Context<Self>) -> Option<Uuid> {
        match drag {
            PaneDrag::Pane(slot, _) => Some(*slot),
            PaneDrag::Session(id, _) => self.slot_for_session(*id, cx),
        }
    }
    fn drop_pane(&mut self, drag: &PaneDrag, w: &mut Window, cx: &mut Context<Self>) {
        let source = self.drag_source(drag, cx);
        let ws = self.panes.workspace.as_mut().unwrap();
        ws.preview = None;
        cx.stop_propagation();
        cx.notify();
        let Some(hit) = ws.hit(w.mouse_position(), source) else {
            return;
        };
        let mut layout = ws.layout.clone();
        let slot = Uuid::new_v4();
        let target = if let Some(source) = source {
            layout
                .move_pane(source, hit.target, ws.width, ws.height)
                .map(|()| source)
        } else {
            layout.insert_drop(slot, hit.target, ws.width, ws.height)
        };
        let target = match target {
            Ok(target) => target,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        };
        if source.is_none()
            && let PaneDrag::Session(session, _) = drag
        {
            if let DragTarget::Center(id) = hit.target {
                let peer = ws.peers.get(&id).cloned();
                let changed = if let Some(peer) = peer {
                    peer.update(cx, |pane, cx| pane.select_local_session(*session, w, cx))
                } else {
                    self.select_local_session(*session, w, cx)
                };
                if !changed {
                    return;
                }
            } else {
                let result = self.controller.for_pane(slot).and_then(|mut c| {
                    c.select_session(*session)?;
                    Ok(c)
                });
                let controller = match result {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = self.controller.forget_pane(slot);
                        self.report(e, w, cx);
                        return;
                    }
                };
                if let Err(e) = self
                    .controller
                    .repo
                    .set_preference_value("pane_layout", &layout)
                {
                    let _ = self.controller.forget_pane(slot);
                    self.report(e, w, cx);
                    return;
                }
                let peer = self.build_peer(controller, slot, w, cx);
                self.panes
                    .workspace
                    .as_mut()
                    .unwrap()
                    .peers
                    .insert(slot, peer);
            }
        }
        let ws = self.panes.workspace.as_mut().unwrap();
        ws.layout = layout;
        self.enter_panes(w, cx);
        self.focus_slot(target, true, w, cx);
        self.record_workspace_chat(cx);
        self.reveal_selected_sidebar_row(w, cx);
        self.save_layout(w, cx);
    }
    fn drag_divider(
        &mut self,
        e: &DragMoveEvent<DragDivider>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = e.drag(cx).0;
        let ws = self.panes.workspace.as_mut().unwrap();
        let geometry = ws.layout.geometry(ws.width, ws.height, &ws.visible);
        let Some(handle) = geometry.dividers.iter().find(|d| {
            d.split == dragged.split && d.before == dragged.before && d.after == dragged.after
        }) else {
            return;
        };
        let delta = match handle.axis {
            SplitAxis::Horizontal => {
                logical_width(e.event.position.x - e.bounds.origin.x)
                    - handle.rect.x
                    - handle.rect.width / 2.
            }
            SplitAxis::Vertical => {
                logical_width(e.event.position.y - e.bounds.origin.y)
                    - handle.rect.y
                    - handle.rect.height / 2.
            }
        };
        if ws
            .layout
            .resize(handle, delta, ws.width, ws.height, &ws.visible)
        {
            ws.save_resize = Some(cx.spawn_in(w, async move |host, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(160))
                    .await;
                let _ = host.update_in(cx, |host, w, cx| host.save_layout(w, cx));
            }));
            cx.notify()
        }
    }
}

impl PaneWorkspace {
    fn hit(&self, point: Point<Pixels>, source: Option<Uuid>) -> Option<DropHit> {
        self.layout.drop_hit(
            source,
            logical_width(point.x - self.drag_origin.x),
            logical_width(point.y - self.drag_origin.y),
            self.width,
            self.height,
            &self.visible,
        )
    }
}
