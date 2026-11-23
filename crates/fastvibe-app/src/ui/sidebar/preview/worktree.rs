//! Keep the worktree hint anchored to its sidebar mark.
use super::*;
use crate::ui::environment::worktree_tag::Label;

#[derive(Default)]
pub(super) struct Hint {
    pub over: bool,
    open: bool,
    anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    timer: Option<Task<()>>,
}

impl CardState {
    pub(super) fn close_worktree(&mut self, cx: &mut Context<Self>) {
        self.worktree.timer = None;
        if std::mem::take(&mut self.worktree.open) {
            cx.notify();
        }
    }

    fn worktree_hover(&mut self, over: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.worktree.over = over;
        if !over {
            self.close_worktree(cx);
            if self.anchor.get().contains(&window.mouse_position()) {
                self.enter(None, window, cx);
            }
            return;
        }
        self.close(cx);
        self.close_pr(cx);
        self.worktree.timer = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = weak.update_in(cx, |state, window, cx| {
                if state.worktree.over && can_show(window, cx) && !window.has_active_dialog(cx) {
                    state.worktree.open = true;
                    cx.notify();
                }
            });
        }));
    }
}

pub(super) fn mark(label: &Label, state: &Entity<CardState>, cx: &gpui_kit::App) -> Div {
    let hint = &state.read(cx).worktree;
    let anchor = hint.anchor.clone();
    let open = hint.open;
    let state = state.clone();
    div()
        .flex_none()
        .on_children_prepainted(move |bounds, window, _| {
            let next = bounds.first().copied();
            if anchor.replace(next) != next && open {
                window.request_animation_frame();
            }
        })
        .child(label.sidebar_mark(cx).on_hover(move |over, window, cx| {
            state.update(cx, |state, cx| state.worktree_hover(*over, window, cx));
        }))
}

pub(super) fn popup(
    label: &Label,
    state: &Entity<CardState>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Option<AnyElement> {
    let hint = &state.read(cx).worktree;
    if !hint.open {
        return None;
    }
    let anchor = hint.anchor.get()?;
    if !can_show(window, cx) || window.has_active_dialog(cx) {
        state.update(cx, |state, cx| state.close_worktree(cx));
        return None;
    }
    let theme = cx.theme();
    let surface = label
        .hint(cx)
        .px(px(10.))
        .py(px(7.))
        .rounded(px(8.))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .border_1()
        .border_color(theme.border)
        .shadow(palette::card_shadow(cx));
    Some(
        deferred(
            Positioner::side(anchor)
                .placement(Placement::Right)
                .align(Align::Center)
                .offset(px(4.))
                .margin(px(8.))
                .child(surface),
        )
        .with_priority(POPUP_PRIORITY - 1)
        .into_any_element(),
    )
}
