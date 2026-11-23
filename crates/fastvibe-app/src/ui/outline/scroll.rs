use super::*;
use gpui_kit::base::motion::Easing;
use std::ops::Range;

pub(super) fn find_scroll_distance(
    line: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
) -> Option<Pixels> {
    let height = viewport.size.height;
    // Scaled line and viewport coordinates can round independently at the exact edge.
    let inset = px(72.) - px(0.01);
    if height <= px(0.)
        || line.top() >= viewport.top() + inset && line.bottom() <= viewport.bottom() - inset
    {
        return None;
    }
    Some(line.top() - viewport.top() - height / 3.)
}

pub(super) fn top_fade(list: ListState, background: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Sample after native layout so the very first restored frame has the right fade.
            let depth = -list.scroll_px_offset_for_scrollbar().y;
            let alpha = Easing::EaseInOut.sample((depth / px(96.)).clamp(0., 1.));
            if alpha > 0. {
                window.paint_quad(fill(
                    bounds,
                    linear_gradient(
                        180.,
                        linear_color_stop(background.opacity(alpha), 0.),
                        linear_color_stop(background.alpha(0.), 1.),
                    ),
                ));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .w_full()
    .h(px(28.))
}

/// This chat's native list. Selection must suspend tail following even while the
/// reader is at the bottom. Index-only scrolling would lose depth within a long reply.
pub(in crate::ui) struct TranscriptScroll {
    pub(super) list: ListState,
    selection_held: bool,
}

impl TranscriptScroll {
    pub(in crate::ui) fn new(count: usize, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(count, ListAlignment::Top, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let owner = cx.weak_entity();
        list.set_scroll_handler(move |_, _, cx| {
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        });
        Self {
            list,
            selection_held: false,
        }
    }

    pub(super) fn set_text_selected(&mut self, selected: bool, near_end: bool) {
        if selected == self.selection_held {
            return;
        }
        self.selection_held = selected;
        if selected {
            self.list.set_follow_mode(FollowMode::Normal);
        } else {
            let reading = self.list.logical_scroll_top();
            self.list.set_follow_mode(FollowMode::Tail);
            if !near_end {
                self.list.scroll_to(reading);
            }
        }
    }

    pub(in crate::ui) fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        // An explicit send or jump wins even during a selection.
        self.list.scroll_to_end();
        if !self.selection_held {
            self.list.set_follow_mode(FollowMode::Tail);
        }
        cx.notify();
    }

    pub(in crate::ui) fn scroll_to_item(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        if index >= self.item_count() {
            return false;
        }
        self.list.scroll_to(ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        cx.notify();
        true
    }

    pub(in crate::ui) fn is_scrolled_up(&self) -> bool {
        !self.list.is_following_tail()
            && self.list.max_offset_for_scrollbar().y > px(0.)
            && self.list.is_scrolled_to_end() != Some(true)
    }

    pub(super) fn reading_offset(&self, near_end: bool) -> Option<ListOffset> {
        // A history return already knows its row and pixel offset before its first
        // layout. Its scrollbar can still report zero extent during a rapid Back/Forward.
        let position = self.list.logical_scroll_top();
        (!near_end
            && !self.list.is_following_tail()
            && self.list.is_scrolled_to_end() != Some(true)
            && position.item_ix < self.item_count())
        .then_some(position)
    }

    pub(in crate::ui) fn item_count(&self) -> usize {
        self.list.item_count()
    }

    pub(in crate::ui) fn remeasure_items(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if range.start <= range.end && range.end <= self.item_count() {
            self.list.remeasure_items(range);
            cx.notify();
        }
    }

    pub(in crate::ui) fn remeasure(&mut self, cx: &mut Context<Self>) {
        self.list.remeasure();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn find_keeps_readable_lines_and_aligns_edge_matches_with_context() {
        let viewport = Bounds::new(point(px(44.), px(100.)), size(px(500.), px(600.)));
        let line = |y| Bounds::new(point(px(51.), px(y)), size(px(8.), px(20.)));
        for y in [172., 320., 608.] {
            assert_eq!(find_scroll_distance(line(y), viewport), None);
        }
        for y in [-10., 171., 609., 950.] {
            let distance = find_scroll_distance(line(y), viewport).unwrap();
            assert!((line(y).top() - distance - viewport.top() - px(200.)).abs() < px(0.01));
        }
    }

    #[::core::prelude::v1::test]
    fn selecting_and_releasing_while_reading_keeps_the_native_row_and_offset() {
        let list = ListState::new(12, ListAlignment::Top, px(0.));
        list.set_follow_mode(FollowMode::Tail);
        let mut scroll = TranscriptScroll {
            list,
            selection_held: false,
        };
        scroll.set_text_selected(true, true);
        assert!(!scroll.list.is_following_tail());
        scroll.list.scroll_to(ListOffset {
            item_ix: 4,
            offset_in_item: px(480.),
        });
        scroll.list.splice(12..12, 3);
        scroll.set_text_selected(true, false);
        scroll.set_text_selected(false, false);
        let pos = scroll.list.logical_scroll_top();
        assert_eq!((pos.item_ix, pos.offset_in_item), (4, px(480.)));
        assert!(!scroll.list.is_following_tail());
        assert_eq!(
            scroll.reading_offset(false).unwrap().offset_in_item,
            px(480.)
        );
        assert!(scroll.reading_offset(true).is_none());
        scroll.set_text_selected(true, false);
        scroll.set_text_selected(false, true);
        assert!(scroll.list.is_following_tail());
    }
}
