use super::*;
use fastvibe_app::presentation::{DiffLine, DiffLineKind, parse_unified_diff};
use gpui_kit::component::FocusableExt;
use std::rc::Rc;

pub(super) struct Review {
    rows: Rc<Vec<DiffLine>>,
    changes: Vec<usize>,
    list: ListState,
    selection: Option<(u32, u32)>,
}

impl Review {
    pub(super) fn from_patch(text: &str) -> Option<Self> {
        let rows = parse_unified_diff(text);
        if !text.lines().any(|line| line.starts_with("@@ ")) || rows.is_empty() {
            return None;
        }
        let changes = change_starts(&rows);
        Some(Self {
            list: ListState::new(rows.len(), ListAlignment::Top, px(160.)),
            rows: Rc::new(rows),
            changes,
            selection: None,
        })
    }

    fn jump(&self, next: bool) {
        let top = self.list.logical_scroll_top();
        let index = if next {
            self.changes
                .iter()
                .find(|&&i| i > top.item_ix)
                .or(self.changes.first())
        } else {
            self.changes
                .iter()
                .rev()
                .find(|&&i| i < top.item_ix || (i == top.item_ix && top.offset_in_item > px(2.)))
                .or(self.changes.last())
        };
        if let Some(&item_ix) = index {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
        }
    }

    fn select(&mut self, line: u32, extend: bool) {
        let anchor = if extend {
            self.selection.map_or(line, |(a, _)| a)
        } else {
            line
        };
        self.selection = Some((anchor, line));
    }

    fn step_selection(&mut self, forward: bool, extend: bool) {
        let current = self.selection.map(|(_, line)| line);
        let top = self.list.logical_scroll_top().item_ix;
        let mut positions = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(ix, row)| row.new_line.map(|line| (ix, line)));
        let target = match current {
            None => positions.find(|(ix, _)| *ix >= top),
            Some(line) if forward => positions.find(|(_, n)| *n > line),
            Some(line) => positions.rev().find(|(_, n)| *n < line),
        };
        if let Some((ix, line)) = target {
            self.select(line, extend);
            self.list.scroll_to_reveal_item(ix);
        }
    }
}

fn change_starts(rows: &[DiffLine]) -> Vec<usize> {
    let mut in_change = false;
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let changed = matches!(row.kind, DiffLineKind::Added | DiffLineKind::Removed);
            let starts = changed && !in_change;
            in_change = changed;
            starts.then_some(index)
        })
        .collect()
}

impl App {
    pub(super) fn review_navigation(&self, cx: &Context<Self>) -> Div {
        let mut bar = div().flex().items_center();
        if self
            .bench
            .review
            .as_ref()
            .is_some_and(|r| r.changes.len() > 1)
        {
            for (id, next, icon, label) in [
                (
                    "prior-change",
                    false,
                    "icons/hugeicons/arrow-up.svg",
                    "上一处变更",
                ),
                (
                    "next-change",
                    true,
                    "icons/hugeicons/arrow-down.svg",
                    "下一处变更",
                ),
            ] {
                bar = bar.child(
                    icon_button(id, icon, px(13.), px(24.), label, false, cx).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(review) = &this.bench.review {
                                review.jump(next);
                                cx.notify();
                            }
                        }),
                    ),
                );
            }
        }
        bar
    }

    pub(super) fn review_body(&self, change: &Change, review: &Review, cx: &Context<Self>) -> Div {
        let git = self
            .bench
            .git
            .as_ref()
            .and_then(|g| g.as_ref().ok()?.as_ref());
        let file = git
            .filter(|g| {
                change.status != 'D'
                    && change.status != 'U'
                    && (change.source != Source::Index
                        || !g
                            .files
                            .iter()
                            .any(|c| c.path == change.path && c.source == Source::Working))
            })
            .map(|g| g.root.join(&change.path));
        let can_mention = file.is_some();
        let rows = review.rows.clone();
        let selection = review.selection.map(|(a, b)| (a.min(b), a.max(b)));
        let app = cx.entity();
        let list = list(review.list.clone(), move |ix, _, cx| {
            let row = &rows[ix];
            let muted = cx.theme().muted_foreground;
            let (color, background, sign) = match row.kind {
                DiffLineKind::Added => (
                    cx.theme().success,
                    palette::tint(cx.theme().success, 0.10),
                    "+",
                ),
                DiffLineKind::Removed => (
                    cx.theme().danger,
                    palette::tint(cx.theme().danger, 0.08),
                    "−",
                ),
                DiffLineKind::Hunk => (muted, cx.theme().secondary, ""),
                DiffLineKind::Context => (muted, Hsla::transparent_black(), ""),
            };
            let new_line = row.new_line;
            let selected =
                selection.is_some_and(|(lo, hi)| new_line.is_some_and(|n| (lo..=hi).contains(&n)));
            let mut item = div()
                .id(("review-line", ix))
                .w_full()
                .flex()
                .items_start()
                .min_h(px(20.))
                .border_l_2()
                .border_color(if sign.is_empty() {
                    Hsla::transparent_black()
                } else {
                    color
                })
                .bg(if selected {
                    cx.theme().accent
                } else {
                    background
                })
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(12.))
                .line_height(px(20.));
            if row.kind == DiffLineKind::Hunk {
                return item
                    .px_2()
                    .text_color(muted)
                    .child(row.text.clone())
                    .into_any_element();
            }
            item = item
                .child(
                    div()
                        .w(px(36.))
                        .pr_1()
                        .text_right()
                        .flex_shrink_0()
                        .text_color(muted)
                        .child(
                            new_line
                                .or(row.old_line)
                                .map(|n| n.to_string())
                                .unwrap_or_default(),
                        ),
                )
                .child(div().w(px(12.)).text_color(color).child(sign))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr_1()
                        .whitespace_normal()
                        .child(row.text.clone()),
                );
            if can_mention && let Some(line) = new_line {
                let app = app.clone();
                item = item.cursor_pointer().on_click(move |event, _, cx| {
                    app.update(cx, |this, cx| {
                        if let Some(review) = &mut this.bench.review {
                            review.select(line, event.modifiers().shift);
                            cx.notify();
                        }
                    });
                });
            }
            item.into_any_element()
        });
        let mut body = div().flex_1().min_h_0().flex().flex_col().child(
            div()
                .id("review-lines")
                .tab_index(0)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(list.flex_1().min_h_0())
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let Some(review) = &mut this.bench.review else {
                        return;
                    };
                    match event.keystroke.key.as_str() {
                        "escape" if review.selection.is_some() => review.selection = None,
                        "up" | "down" if can_mention => review.step_selection(
                            event.keystroke.key == "down",
                            event.keystroke.modifiers.shift,
                        ),
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                })),
        );
        if let (Some(path), Some((lo, hi))) = (file.as_ref(), selection) {
            let path = path.clone();
            let range = if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}-{hi}")
            };
            body = body.child(
                Button::new("mention-diff-selection")
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .label(format!("引用第 {range} 行"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.ensure_composer_session(window, cx).is_none() {
                            return;
                        }
                        let exists = this.controller.active().is_some_and(|s| {
                            s.draft_attachments
                                .iter()
                                .any(|a| a.path.as_ref() == Some(&path))
                        });
                        if !exists {
                            if this
                                .controller
                                .active()
                                .map_or(0, |s| s.draft_attachments.len())
                                + this.pending_attachments().len()
                                >= fastvibe_core::attachment::MAX_DRAFT_ATTACHMENTS
                            {
                                window
                                    .push_notification(Notification::info("附件数量已达上限"), cx);
                                return;
                            }
                            this.attach_paths(vec![path.clone()], window, cx);
                        }
                        let token = format!(" @{}#L{} ", browser::filename(&path), range);
                        this.draft.update(cx, |draft, cx| {
                            draft.insert(token, window, cx);
                            draft.focus(window, cx);
                        });
                        if let Some(review) = &mut this.bench.review {
                            review.selection = None
                        }
                        cx.notify();
                    })),
            );
        } else if can_mention {
            body = body.child(status("点击行号选择，Shift 点击可选多行", cx));
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Review, change_starts, parse_unified_diff};
    #[test]
    fn hunk_navigation_uses_contiguous_changes_and_current_revision_line_numbers() {
        let rows = parse_unified_diff("@@ -5,4 +5,5 @@\n a\n-b\n+B\n c\n+d\n e\n");
        assert_eq!(change_starts(&rows), vec![2, 5]);
        assert_eq!(rows[2].new_line, None);
        assert_eq!(rows[3].new_line, Some(6));
        assert_eq!(rows[5].new_line, Some(8));
    }

    #[test]
    fn shift_selection_keeps_the_original_anchor_in_both_directions() {
        let mut review = Review::from_patch("@@ -0,0 +1,3 @@\n+one\n+two\n+three").unwrap();
        review.select(2, false);
        review.select(3, true);
        assert_eq!(review.selection, Some((2, 3)));
        review.select(1, true);
        assert_eq!(review.selection, Some((2, 1)));
        review.select(3, false);
        assert_eq!(review.selection, Some((3, 3)));
        assert!(Review::from_patch("rename from old\nrename to new").is_none());
    }
}
