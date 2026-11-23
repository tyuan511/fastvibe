//! A session-owned PTY and native cell display. Switching chats leaves running shells intact.
use gpui_kit::component::FocusableExt;
mod input;
mod process;
pub(super) mod reply;
mod screen;

use super::*;
use portable_pty::CommandBuilder;
use process::{Event, Process};
use std::num::NonZeroU16;

const FONT_SIZE: Pixels = px(12.);
const LINE_HEIGHT: Pixels = px(18.);

pub(super) type SessionTerminals<T = TerminalTabs<Entity<TerminalPane>>> =
    std::rc::Rc<std::cell::RefCell<HashMap<Uuid, T>>>;

/// Session-local shell numbers stay stable when a sibling is closed.
pub(super) struct TerminalTabs<T> {
    entries: Vec<(usize, T)>,
    selected: usize,
    next_number: usize,
    replies: HashMap<(SharedString, SharedString), reply::RunRef>,
    pub(super) visible: bool,
}

impl<T> Default for TerminalTabs<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            selected: 0,
            next_number: 1,
            replies: HashMap::new(),
            visible: false,
        }
    }
}

impl<T> TerminalTabs<T> {
    fn push(&mut self, pane: T) {
        self.selected = self.entries.len();
        self.visible = true;
        self.entries.push((self.next_number, pane));
        self.next_number += 1;
    }
    fn active(&self) -> Option<&T> {
        self.entries.get(self.selected).map(|(_, p)| p)
    }
    fn select(&mut self, number: usize) -> Option<&T> {
        self.selected = self.entries.iter().position(|(n, _)| *n == number)?;
        self.visible = true;
        self.active()
    }
    fn close(&mut self) -> T {
        let (_, pane) = self.entries.remove(self.selected);
        self.selected = self.selected.saturating_sub(1);
        pane
    }
}

pub(super) struct TerminalPane {
    tabs: Vec<usize>,
    number: usize,
    command_draft: Option<Entity<TextareaState>>,
    process: Process,
    reply: Option<reply::Running>,
    parser: vt100::Parser<screen::DeviceReplies>,
    status: Option<String>,
    exited: bool,
    exit_code: Option<u32>,
    cwd: PathBuf,
    focus: FocusHandle,
    region_focus: FocusHandle,
    marked: String,
    marked_selection: std::ops::Range<usize>,
    scroll_fraction: f32,
    height: Pixels,
    pane_height: Pixels,
    cell_width: Pixels,
    owner: WeakEntity<App>,
    session: Uuid,
    _events: Task<()>,
}

impl App {
    pub(super) fn worktree_terminals(
        &self,
        id: Uuid,
        path: &Path,
        cx: &gpui_kit::App,
    ) -> HashSet<EntityId> {
        self.terminal_panes
            .borrow()
            .iter()
            .flat_map(|(session, tabs)| tabs.entries.iter().map(move |(_, pane)| (*session, pane)))
            .filter(|(session, pane)| {
                let pane = pane.read(cx);
                !pane.exited && (*session == id || pane.cwd.starts_with(path))
            })
            .map(|(_, pane)| pane.entity_id())
            .collect()
    }

    pub(super) fn close_worktree_terminals(&self, ids: &HashSet<EntityId>, cx: &mut gpui_kit::App) {
        for tabs in self.terminal_panes.borrow_mut().values_mut() {
            let selected = tabs.active().map(Entity::entity_id);
            tabs.entries.retain(|(_, pane)| {
                if !ids.contains(&pane.entity_id()) {
                    return true;
                }
                pane.update(cx, |pane, _| {
                    pane.reply = None;
                    pane.shutdown();
                });
                false
            });
            tabs.selected = tabs
                .entries
                .iter()
                .position(|(_, pane)| Some(pane.entity_id()) == selected)
                .unwrap_or_else(|| tabs.selected.min(tabs.entries.len().saturating_sub(1)));
        }
    }

    pub(super) fn live_terminals(
        &self,
        sessions: &[Uuid],
        cx: &Context<Self>,
    ) -> HashSet<EntityId> {
        let terminals = self.terminal_panes.borrow();
        sessions
            .iter()
            .filter_map(|id| terminals.get(id))
            .flat_map(|tabs| &tabs.entries)
            .filter(|(_, pane)| !pane.read(cx).exited)
            .map(|(_, pane)| pane.entity_id())
            .collect()
    }

    pub(super) fn close_chat_terminals(&self, sessions: &[Uuid], cx: &mut Context<Self>) {
        let mut terminals = self.terminal_panes.borrow_mut();
        for (_, pane) in sessions
            .iter()
            .filter_map(|id| terminals.remove(id))
            .flat_map(|tabs| tabs.entries)
        {
            pane.update(cx, |pane, _| {
                // The retiring chat can no longer accept terminal reply notifications.
                pane.reply = None;
                pane.shutdown();
            });
        }
    }

    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_terminal_visibility(false, window, cx);
    }

    pub(super) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_terminal_visibility(true, window, cx);
    }

    fn set_terminal_visibility(&mut self, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.controller.snapshot.active_session else {
            return;
        };
        let selection = self
            .terminal_panes
            .borrow_mut()
            .get_mut(&id)
            .and_then(|tabs| {
                let pane = tabs.active()?.clone();
                tabs.visible = show || !tabs.visible;
                Some((tabs.visible, pane))
            });
        match selection {
            Some((true, pane)) => pane.read(cx).input_focus(cx).focus(window, cx),
            Some((false, _)) => self.draft.update(cx, |d, cx| d.focus(window, cx)),
            None => self.new_terminal(None, window, cx),
        }
        cx.notify();
    }

    pub(super) fn new_terminal(
        &mut self,
        command: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.controller.active() else {
            return;
        };
        let (id, cwd) = (session.id, session.working_directory.clone());
        if let Some(message) = self.controller.session_closing(id) {
            return self.report(message, window, cx);
        }
        let (process, rx) = match Process::start(&cwd, CommandBuilder::new_default_prog()) {
            Ok(pty) => pty,
            Err(error) => {
                self.report(error, window, cx);
                return;
            }
        };
        let owner = cx.weak_entity();
        let height = self.pane_height();
        let pane = cx.new(|cx| TerminalPane::new(process, rx, cwd, owner, id, height, cx));
        if let Some(command) = command {
            let draft = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx).auto_grow(1, 4);
                state.set_value(command, window, cx);
                state
            });
            pane.update(cx, |p, _| p.command_draft = Some(draft));
        }
        self.terminal_panes
            .borrow_mut()
            .entry(id)
            .or_default()
            .push(pane.clone());
        pane.read(cx).input_focus(cx).focus(window, cx);
        cx.notify();
    }
    fn select_terminal(
        &mut self,
        session: Uuid,
        number: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session != Some(session) {
            return;
        }
        let pane = self
            .terminal_panes
            .borrow_mut()
            .get_mut(&session)
            .and_then(|tabs| tabs.select(number).cloned());
        if let Some(pane) = pane {
            pane.read(cx).input_focus(cx).focus(window, cx);
            cx.notify();
        }
    }
    pub(super) fn present_terminal(
        &self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalPane>> {
        let terminals = self.terminal_panes.borrow();
        let tabs = terminals.get(&id).filter(|tabs| tabs.visible)?;
        let (number, pane) = tabs.entries.get(tabs.selected)?;
        let terminal = pane.read(cx);
        let owner = cx.weak_entity();
        let height = self.pane_height();
        if terminal.owner != owner
            || terminal.pane_height != height
            || terminal.number != *number
            || !terminal
                .tabs
                .iter()
                .copied()
                .eq(tabs.entries.iter().map(|(n, _)| *n))
        {
            pane.update(cx, |terminal, cx| {
                terminal.owner = owner;
                terminal.pane_height = height;
                terminal.number = *number;
                terminal.tabs = tabs.entries.iter().map(|(n, _)| *n).collect();
                cx.notify();
            });
        }
        Some(pane.clone())
    }

    fn close_terminal(&mut self, session: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.snapshot.active_session != Some(session) {
            return;
        }
        let next = {
            let mut terminals = self.terminal_panes.borrow_mut();
            let Some(tabs) = terminals.get_mut(&session).filter(|t| t.active().is_some()) else {
                return;
            };
            let closed = tabs.close();
            closed.update(cx, |pane, cx| {
                pane.finish_reply("终端已关闭", cx);
                pane.shutdown();
            });
            let next = tabs.active().cloned();
            if next.is_none() {
                tabs.visible = false;
                if tabs.replies.is_empty() {
                    terminals.remove(&session);
                }
            }
            next
        };
        if let Some(pane) = next {
            pane.read(cx).input_focus(cx).focus(window, cx);
        } else {
            self.draft.update(cx, |draft, cx| draft.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn close_focused_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(session) = self.controller.snapshot.active_session {
            let focused = self
                .terminal_panes
                .borrow()
                .get(&session)
                .filter(|tabs| tabs.visible)
                .and_then(|tabs| tabs.active())
                .is_some_and(|p| {
                    let terminal = p.read(cx);
                    terminal.owner == cx.weak_entity()
                        && terminal.region_focus.contains_focused(window, cx)
                });
            if focused {
                self.close_terminal(session, window, cx);
                return true;
            }
        }
        for peer in self.panes.peers().cloned().collect::<Vec<_>>() {
            if peer.update(cx, |pane, cx| pane.close_focused_terminal(window, cx)) {
                return true;
            }
        }
        false
    }
}

impl TerminalPane {
    fn new(
        process: Process,
        rx: async_channel::Receiver<Event>,
        cwd: PathBuf,
        owner: WeakEntity<App>,
        session: Uuid,
        pane_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = cx.spawn(async move |weak, cx| {
            while let Ok(first) = rx.recv().await {
                let batch = std::iter::once(first)
                    .chain(std::iter::from_fn(|| rx.try_recv().ok()).take(31))
                    .collect::<Vec<_>>();
                if weak
                    .update(cx, |pane, cx| {
                        for event in batch {
                            match event {
                                Event::Output(bytes) => pane.parser.process(&bytes),
                                Event::Error(msg) => pane.status = Some(msg),
                                Event::Exited(result) => {
                                    pane.exit_code = result.as_ref().ok().copied();
                                    let status = match result {
                                        Ok(0) => "已退出".into(),
                                        Ok(code) => format!("已退出 · {code}"),
                                        Err(e) => e,
                                    };
                                    let report = pane
                                        .exit_code
                                        .map(|c| format!("退出码 {c}"))
                                        .unwrap_or_else(|| status.clone());
                                    pane.finish_reply(&report, cx);
                                    pane.status = Some(status);
                                    pane.exited = true;
                                }
                            }
                        }
                        let replies = std::mem::take(&mut pane.parser.callbacks_mut().0);
                        if !replies.is_empty() {
                            pane.process.send(replies);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let parser = vt100::Parser::new_with_callbacks(
            vt100::Parser::DEFAULT_ROWS,
            vt100::Parser::DEFAULT_COLS,
            2000,
            screen::DeviceReplies::default(),
        );
        Self {
            number: 1,
            tabs: Vec::new(),
            command_draft: None,
            process,
            reply: None,
            parser,
            status: None,
            exited: false,
            exit_code: None,
            cwd,
            focus: cx.focus_handle(),
            region_focus: cx.focus_handle(),
            marked: String::new(),
            marked_selection: 0..0,
            scroll_fraction: 0.,
            height: px(220.),
            pane_height,
            cell_width: px(7.2),
            owner,
            session,
            _events: events,
        }
    }

    fn input_focus(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.command_draft
            .as_ref()
            .map(|d| d.read(cx).focus_handle(cx))
            .unwrap_or_else(|| self.focus.clone())
    }

    fn run_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exited {
            return;
        }
        let Some(draft) = &self.command_draft else {
            return;
        };
        let command = draft.read(cx).value();
        if command.trim().is_empty() {
            return;
        }
        self.paste_text(command.as_ref(), cx);
        self.write(vec![b'\r'], cx);
        self.dismiss_draft(window, cx);
    }

    fn dismiss_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_draft = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn shutdown(&self) {
        self.process.shutdown();
    }

    fn resize(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if bounds.size.width < self.cell_width || bounds.size.height < LINE_HEIGHT {
            return;
        }
        let count = |extent: Pixels, cell: Pixels| {
            NonZeroU16::new((extent / cell).floor().clamp(1., 4096.) as u16).unwrap()
        };
        let rows = count(bounds.size.height, LINE_HEIGHT);
        let cols = count(bounds.size.width, self.cell_width);
        if self.parser.screen().size() != (rows, cols) {
            if let Err(error) = self.process.resize(rows.get(), cols.get()) {
                self.status = Some(error.to_string());
            }
            self.parser.set_size(rows, cols);
            cx.notify();
        }
    }

    fn write(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if !self.exited && !bytes.is_empty() {
            self.parser.screen_mut().set_scrollback(0);
            if !self.process.send(bytes) {
                self.status = Some("终端输入已关闭".to_owned());
            }
            cx.notify();
        }
    }
}

#[derive(Clone, Copy)]
struct ResizeTerminal(Uuid);

fn terminal_height(requested: Pixels, pane_height: Pixels) -> Pixels {
    let max = (pane_height * 0.55).max(px(0.));
    requested.clamp(px(96.).min(max), max)
}
impl Render for ResizeTerminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = font(cx.theme().mono_font_family.clone());
        let system = cx.text_system();
        self.cell_width = system
            .em_advance(system.resolve_font(&mono), FONT_SIZE)
            .unwrap_or(px(7.2));
        let id = self.session;
        let owner = self.owner.clone();
        let weak = cx.weak_entity();
        let focus = self.focus.clone();
        let display = self.render_screen(&mono, window, cx);
        let open_height = terminal_height(self.height, self.pane_height);
        div()
            .w_full()
            .h(open_height)
            .track_focus(&self.region_focus)
            .relative()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(cx.theme().border)
            .key_context(WORKSPACE_CONTROLS)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ResizeTerminal>, _, cx| {
                    if event.drag(cx).0 != this.session {
                        return;
                    }
                    this.height = terminal_height(
                        event.bounds.bottom() - event.event.position.y,
                        this.pane_height,
                    );
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px(px(12.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(app_icon("icons/hugeicons/command.svg").size(crate::ui::tokens::ICON_MD))
                    .child(
                        Button::new("terminal-tabs")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .compact()
                            .label(format!("终端 {}", self.number))
                            .accessibility_label("切换终端")
                            .child(app_icon("icons/hugeicons/arrow-down.svg").size(px(12.)))
                            .dropdown_menu({
                                let tabs = self.tabs.clone();
                                let active = self.number;
                                let owner = owner.clone();
                                move |mut menu, _, _| {
                                    for &number in &tabs {
                                        let owner = owner.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(format!("终端 {number}"))
                                                .checked(active == number)
                                                .on_click(move |_, w, cx| {
                                                    let _ = owner.update(cx, |app, cx| {
                                                        app.select_terminal(id, number, w, cx)
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(cx.theme().muted_foreground)
                            .child(self.cwd.display().to_string()),
                    )
                    .when_some(self.status.clone(), |r, status| {
                        r.child(
                            div()
                                .text_size(px(11.))
                                .text_color(cx.theme().muted_foreground)
                                .child(status),
                        )
                    })
                    .child(
                        Button::new("terminal-add")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .size(px(24.))
                            .p_0()
                            .accessibility_label("新建终端")
                            .tooltip("新建终端")
                            .child(app_icon("icons/hugeicons/add.svg").size(px(14.)))
                            .on_click({
                                let owner = owner.clone();
                                move |_, w, cx| {
                                    let _ = owner.update(cx, |app, cx| {
                                        if app.controller.snapshot.active_session == Some(id) {
                                            app.new_terminal(None, w, cx)
                                        }
                                    });
                                }
                            }),
                    )
                    .child(
                        Button::new("terminal-copy")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .size(px(24.))
                            .p_0()
                            .child(app_icon("icons/hugeicons/copy.svg").size(px(14.)))
                            .accessibility_label("复制当前终端屏幕")
                            .tooltip("复制当前终端屏幕")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.parser.screen().contents(),
                                ))
                            })),
                    )
                    .child(
                        Button::new("terminal-close")
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .size(px(24.))
                            .p_0()
                            .child(app_icon("icons/hugeicons/close.svg").size(px(14.)))
                            .accessibility_label("关闭终端")
                            .tooltip("关闭终端并结束进程")
                            .on_click(move |_, window, cx| {
                                let _ =
                                    owner.update(cx, |app, cx| app.close_terminal(id, window, cx));
                            }),
                    ),
            )
            .child(
                div()
                    .id("terminal-grid")
                    .role(accesskit::Role::Terminal)
                    .aria_label("会话终端")
                    .flex_1()
                    .min_h_0()
                    .mx(px(12.))
                    .mb(px(8.))
                    .relative()
                    .overflow_hidden()
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .key_context("EmbeddedTerminal")
                    .font(mono)
                    .text_size(FONT_SIZE)
                    .line_height(LINE_HEIGHT)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_key_down(cx.listener(Self::handle_key))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                        let delta = e.delta.pixel_delta(LINE_HEIGHT).y / LINE_HEIGHT;
                        this.scroll_fraction += delta;
                        let lines = this.scroll_fraction.trunc() as isize;
                        this.scroll_fraction -= lines as f32;
                        if lines != 0 {
                            let offset = this
                                .parser
                                .screen()
                                .scrollback()
                                .saturating_add_signed(lines);
                            this.parser.screen_mut().set_scrollback(offset);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(display)
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                if let Some(view) = weak.upgrade() {
                                    window.handle_input(
                                        &focus,
                                        ElementInputHandler::new(bounds, view.clone()),
                                        cx,
                                    );
                                    view.update(cx, |pane, cx| pane.resize(bounds, cx));
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    ),
            )
            .when_some(self.command_draft.clone(), |r, draft| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_end()
                        .gap(px(6.))
                        .px(px(12.))
                        .pb(px(8.))
                        .capture_action(cx.listener(
                            |this, action: &gpui_kit::component::input::Enter, w, cx| {
                                if action.shift
                                    || this.command_draft.as_ref().is_none_or(|d| {
                                        !d.read(cx).focus_handle(cx).is_focused(w)
                                            || d.update(cx, |d, cx| {
                                                d.marked_text_range(w, cx).is_some()
                                            })
                                    })
                                {
                                    cx.propagate();
                                    return;
                                }
                                this.run_draft(w, cx);
                                w.prevent_default();
                                cx.stop_propagation();
                            },
                        ))
                        .child(
                            div().min_w_0().flex_1().child(
                                Textarea::new(&draft)
                                    .aria_label("待运行的命令")
                                    .text_size(px(12.))
                                    .font_family(cx.theme().mono_font_family.clone()),
                            ),
                        )
                        .child(
                            Button::new("run-terminal-draft")
                                .focus_ring(false)
                                .small()
                                .label("运行")
                                .tooltip("运行命令 · Enter")
                                .disabled(self.exited)
                                .on_click(cx.listener(|p, _, w, cx| p.run_draft(w, cx))),
                        )
                        .child(
                            Button::new("dismiss-terminal-draft")
                                .focus_ring(false)
                                .small()
                                .ghost()
                                .size(px(24.))
                                .p_0()
                                .accessibility_label("放弃待运行的命令")
                                .tooltip("放弃命令")
                                .child(app_icon("icons/hugeicons/close.svg").size(px(14.)))
                                .on_click(cx.listener(|p, _, w, cx| p.dismiss_draft(w, cx))),
                        ),
                )
            })
            .child(
                resize_handle("terminal-resize", Axis::Vertical)
                    .inside(HandleEdge::Leading)
                    .on_drag(ResizeTerminal(id), |drag, _, _, cx| cx.new(|_| *drag)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{TerminalTabs, px, terminal_height};

    #[test]
    fn opening_command_tabs_preserves_existing_terminals_and_their_numbers() {
        let mut tabs = TerminalTabs::default();
        tabs.push("first process");
        tabs.visible = false;
        tabs.push("second process");
        tabs.push("third process");
        assert!(tabs.visible);
        assert_eq!(tabs.select(2), Some(&"second process"));
        assert_eq!(tabs.close(), "second process");
        assert_eq!(tabs.active(), Some(&"first process"));
        assert_eq!(tabs.select(2), None);
        assert_eq!(tabs.select(3), Some(&"third process"));
        tabs.push("fourth process");
        assert_eq!(tabs.select(4), Some(&"fourth process"));
        assert_eq!(tabs.select(1), Some(&"first process"));
        assert_eq!(tabs.close(), "first process");
        assert_eq!(tabs.active(), Some(&"third process"));
    }

    #[test]
    fn terminal_resizes_with_its_pane_even_below_the_preferred_minimum() {
        assert_eq!(terminal_height(px(220.), px(800.)), px(220.));
        assert_eq!(terminal_height(px(500.), px(300.)), px(165.));
        assert_eq!(terminal_height(px(40.), px(300.)), px(96.));
        assert_eq!(terminal_height(px(500.), px(80.)), px(44.));
        assert_eq!(terminal_height(px(500.), px(0.)), px(0.));
    }
}
