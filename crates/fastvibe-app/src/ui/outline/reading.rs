//! Navigation history keeps the native scroll anchor, including the pixel offset within a tall row.
use super::*;
use fastvibe_app::presentation::{MessagePart, StepItem};
use std::collections::VecDeque;

const REMEMBERED: usize = 200;

#[derive(Clone, Default)]
pub(in crate::ui) struct ReadingHistory(Rc<RefCell<VecDeque<(Uuid, ReadingPlace)>>>);

struct ReadingPlace {
    position: ListOffset,
    row: DisplayRow,
}

impl ReadingHistory {
    fn take(&self, session: Uuid) -> Option<ReadingPlace> {
        let mut saved = self.0.borrow_mut();
        let index = saved.iter().position(|(id, _)| *id == session)?;
        saved.remove(index).map(|(_, place)| place)
    }

    fn leave(&self, session: Uuid, place: Option<ReadingPlace>) {
        self.take(session);
        if let Some(place) = place {
            let mut saved = self.0.borrow_mut();
            saved.push_back((session, place));
            if saved.len() > REMEMBERED {
                saved.pop_front();
            }
        }
    }
}

fn first_entry(row: &DisplayRow) -> DisplayRow {
    match row {
        DisplayRow::Message { run_id, parts } => DisplayRow::Message {
            run_id: *run_id,
            parts: parts.first().copied().into_iter().collect(),
        },
        DisplayRow::StepGroup { run_id, items } => DisplayRow::StepGroup {
            run_id: *run_id,
            items: items.first().cloned().into_iter().collect(),
        },
        row => row.clone(),
    }
}

// Track the same content block when new fragments or adjacent work arrive.
fn holds_part(row: &DisplayRow, part: MessagePart) -> bool {
    match row {
        DisplayRow::Message { parts, .. } => parts.contains(&part),
        DisplayRow::StepGroup { items, .. } => items
            .iter()
            .any(|item| matches!(item, StepItem::ForwardedPrompt {part: p, ..} if *p == part)),
        _ => false,
    }
}

fn locate(rows: &[DisplayRow], old_index: usize, old: &DisplayRow) -> Option<usize> {
    let matches = |row: &DisplayRow| {
        if row.run_id() != old.run_id() {
            return false;
        }
        match old {
            DisplayRow::Message { parts, .. } => parts.first().is_some_and(|p| holds_part(row, *p)),
            DisplayRow::StepGroup { items, .. } => match items.first() {
                Some(StepItem::ForwardedPrompt { part, .. }) => holds_part(row, *part),
                Some(first) => {
                    matches!(row, DisplayRow::StepGroup { items, .. } if items.contains(first))
                }
                None => false,
            },
            other => row == other,
        }
    };
    if rows.get(old_index).is_some_and(matches) {
        Some(old_index)
    } else {
        rows.iter().position(matches)
    }
}

impl ReadingPlace {
    fn at(rows: &[DisplayRow], position: ListOffset) -> Option<Self> {
        Some(Self {
            row: first_entry(rows.get(position.item_ix)?),
            position,
        })
    }

    fn resolve(&self, rows: &[DisplayRow]) -> Option<ListOffset> {
        Some(ListOffset {
            item_ix: locate(rows, self.position.item_ix, &self.row)?,
            offset_in_item: self.position.offset_in_item,
        })
    }
}

impl App {
    pub(in crate::ui) fn remember_reading_place(&self, cx: &Context<Self>) {
        let Some(session) = self.display_cursor.map(|c| c.session_id) else {
            return;
        };
        let state = self.scroller.read(cx);
        let place = state
            .reading_offset(self.navigator.near_end)
            .and_then(|position| ReadingPlace::at(&self.display_rows, position));
        self.reading_history.leave(session, place);
    }

    pub(in crate::ui) fn update_scroller(
        &mut self,
        keep: usize,
        suffix: Vec<DisplayRow>,
        cx: &mut Context<Self>,
    ) {
        let next_cursor = self.controller.view.as_ref().map(|v| v.cursor);
        let session = next_cursor.map(|c| c.session_id);
        let switched = self.display_cursor.map(|c| c.session_id) != session;
        let place = if switched {
            self.turn_changes.clear();
            let saved = session.and_then(|id| self.reading_history.take(id));
            self.remember_reading_place(cx);
            self.navigator.near_end = false;
            saved.filter(|_| self.navigating)
        } else {
            None
        };
        let list = &self.scroller.read(cx).list;
        let before = list.logical_scroll_top();
        let anchor = place.or_else(|| {
            if !switched && before.item_ix >= keep && !list.is_following_tail() {
                ReadingPlace::at(&self.display_rows, before)
            } else {
                None
            }
        });
        self.display_cursor = next_cursor;
        self.display_rows.truncate(keep);
        self.display_rows.extend(suffix);
        let count = self.display_rows.len();
        let resolved = anchor
            .as_ref()
            .and_then(|place| place.resolve(&self.display_rows));
        if switched {
            self.scroller = cx.new(|cx| {
                let state = TranscriptScroll::new(count, cx);
                if let Some(position) = resolved {
                    state.list.scroll_to(position);
                }
                state
            });
            return;
        }
        self.scroller.update(cx, |s, cx| {
            let old = s.item_count();
            if count != old {
                let common = old.min(count);
                s.list.splice(common..old, count - common);
            }
            if let Some(position) = resolved
                && before.item_ix != position.item_ix
            {
                s.list.scroll_to(position);
            }
            // The prior row may gain or lose the final actions when the next turn starts.
            s.remeasure_items(keep.saturating_sub(1)..count, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayRow, MessagePart, ReadingPlace, StepItem, Uuid, first_entry, locate, px};
    use gpui_kit::{FollowMode, ListAlignment, ListOffset, ListState};

    #[test]
    fn history_tracks_an_entry_when_streamed_prose_or_work_is_regrouped() {
        let run = Uuid::new_v4();
        let other = Uuid::new_v4();
        let part = |message| MessagePart { message, block: 0 };
        let message = |run_id, messages: &[usize]| DisplayRow::Message {
            run_id,
            parts: messages.iter().map(|m| part(*m)).collect(),
        };
        let old = first_entry(&message(run, &[1, 2]));
        let tool = StepItem::Tool {
            run_id: run,
            index: 4,
        };
        let group = |items| DisplayRow::StepGroup { run_id: run, items };
        let work = group(vec![tool.clone()]);
        let rows = [
            message(other, &[1, 2]),
            message(run, &[0]),
            group(vec![
                StepItem::ForwardedPrompt {
                    run_id: run,
                    part: part(1),
                },
                tool,
            ]),
            message(run, &[3]),
        ];
        assert_eq!(locate(&rows, 0, &old), Some(2));
        assert_eq!(locate(&rows, 1, &work), Some(2));
        assert_eq!(
            locate(&[message(run, &[0, 1, 2])], 2, &first_entry(&rows[2])),
            Some(0)
        );
        assert_eq!(locate(&rows, 8, &message(run, &[42])), None);
        assert_eq!(locate(&[message(other, &[1])], 0, &old), None);
    }

    #[test]
    fn native_list_keeps_pixel_depth_through_prepends_folds_and_remeasurement() {
        // Exercise the actual GPUI list state without a window or user input.
        let list = ListState::new(14, ListAlignment::Top, px(0.));
        list.set_follow_mode(FollowMode::Tail);
        list.scroll_to(ListOffset {
            item_ix: 4,
            offset_in_item: px(175.),
        });
        let run_id = Uuid::new_v4();
        let row = |message| DisplayRow::Message {
            run_id,
            parts: vec![MessagePart { message, block: 0 }],
        };
        let mut rows: Vec<_> = (0..14).map(row).collect();
        let place = ReadingPlace::at(&rows, list.logical_scroll_top()).unwrap();
        for expected in [9, 1, 1, 0, 3] {
            let old = place.resolve(&rows).unwrap().item_ix;
            rows.swap(old, expected);
            list.scroll_to(place.resolve(&rows).unwrap());
            list.remeasure_items(0..list.item_count());
            let top = list.logical_scroll_top();
            assert_eq!(top.item_ix, expected);
            assert_eq!(top.offset_in_item, px(175.));
            assert!(!list.is_following_tail());
        }
    }
}
