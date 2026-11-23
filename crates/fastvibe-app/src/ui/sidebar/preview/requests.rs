//! Side-by-side pull request cards share pointer and dismissal state.
use super::*;
use fastvibe_core::repository::GitHubReference;

const OPEN_DELAY: Duration = Duration::from_millis(400);
const CLOSE_DELAY: Duration = Duration::from_millis(200);

type MeasuredBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

#[derive(Default)]
pub(super) struct Cards {
    pub badge_over: bool,
    pub open: bool,
    badge_anchor: MeasuredBounds,
    timer: Option<Task<()>>,
    escape: Option<Subscription>,
    bounds: MeasuredBounds,
    detail: Detail,
}

#[derive(Default)]
struct Detail {
    hovered: Option<Trigger>,
    open: Option<Trigger>,
    open_timer: Option<Task<()>>,
    close_timer: Option<Task<()>>,
    bounds: MeasuredBounds,
}

#[derive(Clone)]
struct Trigger {
    reference: GitHubReference,
    anchor: MeasuredBounds,
}

fn contains(bounds: &MeasuredBounds, point: Point<Pixels>) -> bool {
    bounds.get().is_some_and(|rect| rect.contains(&point))
}

impl Cards {
    pub fn contains(&self, point: Point<Pixels>) -> bool {
        self.open && (contains(&self.bounds, point) || contains(&self.detail.bounds, point))
    }

    fn can_close(&self, pointer: Point<Pixels>) -> bool {
        self.open && !self.badge_over && !self.contains(pointer)
    }

    fn trigger_to_open(
        &self,
        reference: &GitHubReference,
        pointer: Point<Pixels>,
    ) -> Option<Trigger> {
        self.detail
            .hovered
            .as_ref()
            .filter(|trigger| {
                self.open && &trigger.reference == reference && contains(&trigger.anchor, pointer)
            })
            .cloned()
    }
}

impl CardState {
    pub(super) fn close_pr(&mut self, cx: &mut Context<Self>) {
        self.requests.timer = None;
        self.requests.escape = None;
        self.requests.bounds.set(None);
        self.requests.detail = Detail::default();
        if std::mem::take(&mut self.requests.open) {
            cx.notify();
        }
    }

    fn dismiss_pr(&mut self, cx: &mut Context<Self>) {
        if self.requests.detail.open.is_some() {
            self.close_detail(cx);
        } else {
            self.close_pr(cx);
        }
    }

    fn open_pr(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.requests.open = true;
        let owner = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        self.requests.escape = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            if key.key == "escape"
                && !key.modifiers.modified()
                && window.window_handle().window_id() == window_id
                && can_show(window, cx)
                && !window.has_active_dialog(cx)
                && owner
                    .update(cx, |state, cx| {
                        if !state.requests.open {
                            return false;
                        }
                        state.dismiss_pr(cx);
                        true
                    })
                    .unwrap_or(false)
            {
                window.prevent_default();
                cx.stop_propagation();
            }
        }));
        cx.notify();
    }

    pub(super) fn pr_hover(&mut self, over: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.requests.badge_over = over;
        self.requests.timer = None;
        if over {
            self.close(cx);
            self.close_worktree(cx);
            if !self.requests.open {
                self.requests.timer = Some(cx.spawn_in(window, async move |weak, cx| {
                    cx.background_executor().timer(OPEN_DELAY).await;
                    let _ = weak.update_in(cx, |state, window, cx| {
                        if state.requests.badge_over
                            && can_show(window, cx)
                            && !window.has_active_dialog(cx)
                        {
                            state.open_pr(window, cx);
                        }
                    });
                }));
            }
        } else if self.requests.open {
            self.defer_pr_close(window, cx);
        } else {
            self.resume_chat_preview(window, cx);
        }
    }

    fn resume_chat_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor.get().contains(&window.mouse_position()) {
            self.enter(None, window, cx);
        }
    }

    fn defer_pr_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.requests.timer = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(CLOSE_DELAY).await;
            let _ = weak.update_in(cx, |state, window, cx| {
                if state.requests.can_close(window.mouse_position()) {
                    state.close_pr(cx);
                    state.resume_chat_preview(window, cx);
                }
            });
        }));
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        let detail = &mut self.requests.detail;
        detail.open_timer = None;
        detail.close_timer = None;
        detail.bounds.set(None);
        if detail.open.take().is_some() {
            cx.notify();
        }
    }

    fn defer_detail_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(trigger) = &self.requests.detail.open else {
            return;
        };
        let reference = trigger.reference.clone();
        self.requests.detail.close_timer = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(CLOSE_DELAY).await;
            let _ = weak.update_in(cx, |state, window, cx| {
                let detail = &mut state.requests.detail;
                let position = window.mouse_position();
                if detail.open.as_ref().is_some_and(|trigger| {
                    trigger.reference == reference && !contains(&trigger.anchor, position)
                }) && !contains(&detail.bounds, position)
                {
                    // A different row may already have an opening timer.
                    detail.open = None;
                    detail.bounds.set(None);
                    cx.notify();
                }
            });
        }));
    }

    fn hover_request(
        &mut self,
        trigger: &Trigger,
        over: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let detail = &mut self.requests.detail;
        let opened = detail
            .open
            .as_ref()
            .is_some_and(|open| open.reference == trigger.reference);
        if !over {
            if detail
                .hovered
                .as_ref()
                .is_some_and(|hovered| hovered.reference == trigger.reference)
            {
                detail.hovered = None;
                detail.open_timer = None;
            }
            if opened {
                self.defer_detail_close(window, cx);
            }
            return;
        }
        self.requests.timer = None;
        detail.hovered = Some(trigger.clone());
        if opened {
            detail.open_timer = None;
            detail.close_timer = None;
            return;
        }
        let reference = trigger.reference.clone();
        self.defer_detail_close(window, cx);
        self.requests.detail.open_timer = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(OPEN_DELAY).await;
            let _ = weak.update_in(cx, |state, window, cx| {
                if can_show(window, cx)
                    && let Some(trigger) = state
                        .requests
                        .trigger_to_open(&reference, window.mouse_position())
                {
                    state.requests.detail.close_timer = None;
                    state.requests.detail.bounds.set(None);
                    state.requests.detail.open = Some(trigger);
                    cx.notify();
                }
            });
        }));
    }
}

fn list_row(
    reference: &GitHubReference,
    button: Button,
    state: &Entity<CardState>,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    let detail = &state.read(cx).requests.detail;
    let opened = detail
        .open
        .as_ref()
        .filter(|open| &open.reference == reference);
    let current = opened.is_some();
    let trigger = opened
        .or_else(|| {
            detail
                .hovered
                .as_ref()
                .filter(|hovered| &hovered.reference == reference)
        })
        .cloned()
        .unwrap_or_else(|| Trigger {
            reference: reference.clone(),
            anchor: Default::default(),
        });
    let anchor = trigger.anchor.clone();
    let state = state.clone();
    div()
        .on_children_prepainted(move |bounds, window, _| {
            let bounds = bounds.first().copied();
            if anchor.replace(bounds) != bounds && current {
                window.request_animation_frame();
            }
        })
        .id(SharedString::from(format!("pr-row-{}", reference.url())))
        .on_hover(move |over, window, cx| {
            state.update(cx, |state, cx| {
                state.hover_request(&trigger, *over, window, cx)
            });
        })
        .child(button.when(current, |button| button.bg(cx.theme().accent)))
}

pub(super) fn badge(
    items: &[pull_requests::Item],
    state: &Entity<CardState>,
    cx: &gpui_kit::App,
) -> Div {
    let cards = &state.read(cx).requests;
    let anchor = cards.badge_anchor.clone();
    let open = cards.open;
    let single = items.len() == 1;
    let state = state.clone();
    div()
        .flex_none()
        .on_children_prepainted(move |bounds, window, _| {
            let bounds = bounds.first().copied();
            if anchor.replace(bounds) != bounds && single && open {
                window.request_animation_frame();
            }
        })
        .child(
            pull_requests::badge(items, cx)
                .when(open, |badge| badge.bg(cx.theme().sidebar_accent))
                .on_hover(move |over, window, cx| {
                    state.update(cx, |state, cx| state.pr_hover(*over, window, cx));
                }),
        )
}

pub(super) fn render(
    items: &[pull_requests::Item],
    state: &Entity<CardState>,
    store: &Entity<panes::PullRequests>,
    anchor: Bounds<Pixels>,
    window: &Window,
    cx: &mut gpui_kit::App,
) -> Vec<AnyElement> {
    pull_requests::load_details(items, store, cx);
    let detail = state.read(cx).requests.detail.open.clone();
    let selected = detail
        .as_ref()
        .filter(|_| items.len() > 1)
        .and_then(|trigger| {
            items
                .iter()
                .take(pull_requests::LISTED)
                .find(|item| item.reference == trigger.reference)
        });
    if detail.is_some() && selected.is_none() {
        state.update(cx, |state, cx| state.close_detail(cx));
    }
    let (body, mut anchor, offset) = if let [item] = items {
        (
            pull_requests::reference_card(item, store, window, cx),
            state.read(cx).requests.badge_anchor.get().unwrap_or(anchor),
            px(4.),
        )
    } else {
        (
            pull_requests::list_card(items, store.read(cx), window, cx, |reference, button| {
                list_row(reference, button, state, cx)
            }),
            anchor,
            px(10.),
        )
    };
    anchor.origin.y += px(4.);
    let bounds = state.read(cx).requests.bounds.clone();
    let outer = state.clone();
    let list = Positioner::side(anchor)
        .placement(Placement::Right)
        .align(Align::Start)
        .offset(offset)
        .margin(px(8.))
        .on_position(move |position| bounds.set(Some(position.bounds)))
        .child(
            body.id("sidebar-pr-preview")
                .occlude()
                .on_hover(move |over, window, cx| {
                    outer.update(cx, |state, cx| {
                        if *over {
                            state.requests.timer = None;
                        } else if !state.requests.badge_over {
                            state.defer_pr_close(window, cx);
                        }
                    });
                }),
        );
    let mut cards = vec![
        deferred(list)
            .with_priority(POPUP_PRIORITY - 1)
            .into_any_element(),
    ];
    if let Some((item, mut anchor)) = selected.zip(detail.and_then(|trigger| trigger.anchor.get()))
    {
        anchor.origin.y += px(4.);
        let bounds = state.read(cx).requests.detail.bounds.clone();
        let state = state.clone();
        let detail = Positioner::side(anchor)
            .placement(Placement::Right)
            .align(Align::Start)
            .offset(px(4.))
            .margin(px(8.))
            .on_position(move |position| bounds.set(Some(position.bounds)))
            .child(
                pull_requests::reference_card(item, store, window, cx)
                    .id(SharedString::from(format!(
                        "sidebar-pr-detail-{}",
                        item.reference.url()
                    )))
                    .occlude()
                    .on_hover(move |over, window, cx| {
                        state.update(cx, |state, cx| {
                            if *over {
                                state.requests.timer = None;
                                state.requests.detail.close_timer = None;
                            } else {
                                state.defer_detail_close(window, cx);
                                state.defer_pr_close(window, cx);
                            }
                        });
                    }),
            );
        cards.push(
            deferred(detail)
                .with_priority(POPUP_PRIORITY)
                .into_any_element(),
        );
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(
            point(gpui_kit::px(x), gpui_kit::px(y)),
            size(gpui_kit::px(width), gpui_kit::px(height)),
        )
    }

    #[::core::prelude::v1::test]
    fn moving_to_the_list_or_its_detail_keeps_the_parent_visible() {
        let mut cards = Cards {
            open: true,
            ..Cards::default()
        };
        cards.bounds.set(Some(rect(20., 20., 100., 60.)));
        cards.detail.bounds.set(Some(rect(124., 20., 100., 90.)));
        assert!(!cards.can_close(point(gpui_kit::px(90.), gpui_kit::px(30.))));
        assert!(!cards.can_close(point(gpui_kit::px(150.), gpui_kit::px(30.))));
        let outside = point(gpui_kit::px(240.), gpui_kit::px(75.));
        assert!(cards.can_close(outside));
        cards.badge_over = true;
        assert!(!cards.can_close(outside));
        cards.badge_over = false;
        cards.open = false;
        assert!(!cards.contains(point(gpui_kit::px(150.), gpui_kit::px(30.))));
    }

    #[::core::prelude::v1::test]
    fn delayed_detail_only_uses_the_row_still_under_the_pointer() {
        let first = GitHubReference::parse("https://github.com/owner/first/pull/3").unwrap();
        let second = GitHubReference::parse("https://github.com/owner/second/pull/3").unwrap();
        let anchor = rect(20., 35., 100., 32.);
        let inside = anchor.center();
        let outside = point(gpui_kit::px(45.), gpui_kit::px(29.));
        let mut cards = Cards {
            open: true,
            detail: Detail {
                hovered: Some(Trigger {
                    reference: second.clone(),
                    anchor: Rc::new(Cell::new(Some(anchor))),
                }),
                ..Detail::default()
            },
            ..Cards::default()
        };
        assert!(cards.trigger_to_open(&first, inside).is_none());
        assert!(cards.trigger_to_open(&second, outside).is_none());
        assert_eq!(
            cards.trigger_to_open(&second, inside).unwrap().anchor.get(),
            Some(anchor)
        );
        cards.open = false;
        assert!(cards.trigger_to_open(&second, inside).is_none());
    }
}
