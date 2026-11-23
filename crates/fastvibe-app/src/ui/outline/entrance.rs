//! Motion belongs to one mounted chat. A recycled list row keeps the time of its first appearance.
use super::*;
use fastvibe_app::presentation::{ProposalSource, RowKind, StepItem, TimelineEntry};
use gpui_kit::base::motion::Easing;
use gpui_kit::base::text::MarkdownExtensions;
use std::collections::BTreeMap;
use std::time::Instant;

const OPEN_MS: u64 = 320;
const ENTRY_MS: u64 = 220;
const FRESH_FOR: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Row {
    Entry(TimelineEntry, usize),
    Files(Uuid),
    End(Uuid),
    Status(Uuid),
}

impl Row {
    fn of(row: &DisplayRow) -> Self {
        let run_id = row.run_id();
        let (kind, index, block) = match row {
            DisplayRow::Message { parts, .. } => {
                let part = parts[0];
                (RowKind::Message, part.message, part.block)
            }
            DisplayRow::StepGroup { items, .. } => match items[0] {
                StepItem::ForwardedPrompt { part, .. } => {
                    (RowKind::Message, part.message, part.block)
                }
                StepItem::Thinking {
                    message_index,
                    block_index,
                    ..
                } => (RowKind::Message, message_index, block_index),
                StepItem::ToolOutput { index, .. } => (RowKind::Message, index, 0),
                StepItem::Tool { index, .. } => (RowKind::Tool, index, 0),
                StepItem::Task { index, .. } => (RowKind::Task, index, 0),
                StepItem::Activity { index, .. } => (RowKind::Activity, index, 0),
            },
            DisplayRow::Plan { source, .. } => match *source {
                ProposalSource::Plan(i) => (RowKind::Plan, i, 0),
                ProposalSource::Tool(i) => (RowKind::Tool, i, 0),
            },
            DisplayRow::Interaction { index, .. } => (RowKind::Interaction, *index, 0),
            DisplayRow::Notice { index, .. } => (RowKind::Notice, *index, 0),
            DisplayRow::Compaction { index, .. } => (RowKind::Compaction, *index, 0),
            DisplayRow::RateLimitWarning { index, .. } => (RowKind::RateLimit, *index, 0),
            DisplayRow::Git { index, .. } => (RowKind::Git, *index, 0),
            DisplayRow::FileChanges { .. } => return Self::Files(run_id),
            DisplayRow::Error { .. } | DisplayRow::Stopped { .. } => return Self::End(run_id),
            DisplayRow::LiveTurn { .. } => return Self::Status(run_id),
        };
        Self::Entry(
            TimelineEntry {
                run_id,
                kind,
                index,
            },
            block,
        )
    }
}

#[derive(Clone, Copy)]
struct Rise {
    starts: Instant,
    duration: Duration,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Target {
    Row(Row),
    Block(Row, usize, usize),
}

fn stage(body: AnyElement, progress: f32) -> AnyElement {
    if progress >= 1. {
        body
    } else {
        div()
            .min_w_0()
            .w_full()
            .relative()
            .top(px(4. * (1. - progress)))
            .opacity(progress)
            .child(body)
            .into_any_element()
    }
}

#[derive(Clone)]
pub(in crate::ui) struct ProseEntrance {
    state: Entity<Entrance>,
    row: Row,
    frame: Instant,
}

impl ProseEntrance {
    pub(in crate::ui) fn decorate(
        &self,
        doc: usize,
        extensions: MarkdownExtensions,
    ) -> MarkdownExtensions {
        let Self { state, row, frame } = self.clone();
        extensions.decorate_blocks(move |range, body, _, cx| {
            let key = (doc, range.start);
            let entrance = state.read(cx);
            if entrance.settling.is_some() {
                let state = state.clone();
                div()
                    .min_w_0()
                    .w_full()
                    .child(body)
                    .on_children_prepainted(move |children, _, cx| {
                        if let Some(&bounds) = children.first() {
                            state.update(cx, |s, _| {
                                s.measured.entry(row).or_default().insert(key, bounds);
                            });
                        }
                    })
                    .into_any_element()
            } else if let Some(rise) = entrance.playing.get(&Target::Block(row, doc, range.start)) {
                stage(body, rise.progress(frame))
            } else {
                body
            }
        })
    }
}

impl Rise {
    fn progress(self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.starts).as_secs_f32();
        let t = (elapsed / self.duration.as_secs_f32()).min(1.);
        Easing::cubic_bezier(0.22, 1., 0.36, 1.)
            .expect("valid CSS curve")
            .sample(t)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct ScrollGeometry {
    top: Pixels,
    height: Pixels,
}

#[derive(Default)]
struct Settling {
    frames: usize,
    previous: Option<ScrollGeometry>,
}

struct Entrance {
    seen: usize,
    settling: Option<Settling>,
    fresh: HashMap<TimelineEntry, Instant>,
    playing: HashMap<Target, Rise>,
    measured: HashMap<Row, BTreeMap<(usize, usize), Bounds<Pixels>>>,
}

impl Entrance {
    fn new(known: usize) -> Self {
        Self {
            seen: known,
            settling: Some(Settling::default()),
            fresh: HashMap::new(),
            playing: HashMap::new(),
            measured: HashMap::new(),
        }
    }

    fn sync(&mut self, timeline: &[TimelineEntry], now: Instant, reduced: bool) {
        self.measured.clear();
        if reduced {
            self.settling = None;
            self.fresh.clear();
            self.playing.clear();
        } else {
            self.fresh
                .retain(|_, at| now.duration_since(*at) < FRESH_FOR);
            // Keep a finished block until its entry ages out so scrolling back
            // during that first second cannot start it a second time.
            self.playing.retain(|row, rise| {
                now < rise.starts + rise.duration
                    || matches!(row, Target::Row(Row::Entry(key, _)) if self.fresh.contains_key(key))
            });
            if let Some(added) = timeline.get(self.seen..) {
                for &entry in added {
                    if !matches!(
                        entry.kind,
                        RowKind::Usage | RowKind::RunStatus | RowKind::Diff
                    ) {
                        self.fresh.insert(entry, now);
                    }
                }
            }
        }
        self.seen = timeline.len();
    }

    fn tracking(&self) -> bool {
        self.settling.is_some() || !self.fresh.is_empty() || !self.playing.is_empty()
    }

    fn progress(&self, row: Row, now: Instant) -> f32 {
        if self.settling.is_some() {
            return 0.;
        }
        if let Some(rise) = self.playing.get(&Target::Row(row)) {
            return rise.progress(now);
        }
        if let Row::Entry(key, _) = row
            && self.is_fresh(key, now)
        {
            return 0.;
        }
        1.
    }

    fn is_fresh(&self, key: TimelineEntry, now: Instant) -> bool {
        self.fresh
            .get(&key)
            .is_some_and(|at| now.duration_since(*at) < FRESH_FOR)
    }

    /// Take a single snapshot of what is actually visible, after the list restores its anchor.
    fn laid_out(
        &mut self,
        visible: &[(Row, Bounds<Pixels>)],
        viewport: Bounds<Pixels>,
        now: Instant,
        scroll_geometry: impl FnOnce() -> ScrollGeometry,
    ) -> bool {
        if let Some(settling) = &mut self.settling {
            // Measuring offscreen rows can move the restored anchor even when both
            // visible edge rows look identical. Sample the list after its layout.
            let current = scroll_geometry();
            settling.frames += 1;
            if settling.previous != Some(current) && settling.frames < 6 {
                settling.previous = Some(current);
                return true;
            }
            let mut targets = Vec::new();
            for (row, _) in visible {
                if let Some(blocks) = self.measured.get(row) {
                    targets.extend(
                        blocks
                            .iter()
                            .filter(|(_, b)| {
                                b.size.height > Pixels::ZERO
                                    && b.bottom() > viewport.top()
                                    && b.top() < viewport.bottom()
                            })
                            .map(|(&(doc, start), _)| Target::Block(*row, doc, start)),
                    );
                } else {
                    targets.push(Target::Row(*row));
                }
            }
            let step = (160. / targets.len().saturating_sub(1).max(1) as f64).min(20.);
            for (i, target) in targets.into_iter().enumerate() {
                self.playing.insert(
                    target,
                    Rise {
                        starts: now + Duration::from_secs_f64(step * i as f64 / 1000.),
                        duration: Duration::from_millis(OPEN_MS),
                    },
                );
            }
            self.settling = None;
            self.fresh.clear();
            return true;
        }

        let mut animate = false;
        for &(row, _) in visible {
            if let Row::Entry(key, _) = row
                && self.is_fresh(key, now)
            {
                self.playing.entry(Target::Row(row)).or_insert(Rise {
                    starts: now,
                    duration: Duration::from_millis(ENTRY_MS),
                });
            }
            animate |= self
                .playing
                .get(&Target::Row(row))
                .is_some_and(|rise| now < rise.starts + rise.duration);
        }
        animate
            || self.playing.iter().any(|(key, rise)| {
                matches!(key, Target::Block(..)) && now < rise.starts + rise.duration
            })
    }
}

#[derive(IntoElement)]
pub(super) struct ConversationList {
    pub(super) owner: WeakEntity<App>,
    pub(super) scroller: Entity<TranscriptScroll>,
    pub(super) positions: RowPositions,
}

impl RenderOnce for ConversationList {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let nav = &owner.read(cx).navigator;
        let near_end = nav.near_end;
        let touch_here = gpui_kit::base::TextSelection::touch_selection(w, cx).is_some_and(|s| {
            !s.is_empty()
                && nav
                    .viewport
                    .is_some_and(|b| b.intersects(&s.start()) || b.intersects(&s.end()))
        });
        let selected = (nav.selection_here || touch_here)
            && gpui_kit::base::TextSelection::has_selection(w, cx);
        let native = self.scroller.update(cx, |s, _| {
            s.set_text_selected(selected, near_end);
            s.list.clone()
        });
        let motion = w.use_keyed_state(
            ("thread-entrance", self.scroller.entity_id()),
            cx,
            |_, cx| Entrance::new(owner.read(cx).controller.timeline.len()),
        );
        let now = Instant::now();
        let reduced = cx.reduce_motion();
        motion.update(cx, |state, cx| {
            state.sync(&owner.read(cx).controller.timeline, now, reduced)
        });
        let tracking = motion.read(cx).tracking();
        let opening = motion.read(cx).settling.is_some();
        let prose_motion = opening
            || motion
                .read(cx)
                .playing
                .keys()
                .any(|key| matches!(key, Target::Block(..)));
        let positions = self.positions.clone();
        let row_motion = motion.clone();
        let row_owner = self.owner;
        let rows = list(native.clone(), move |index, window, cx| {
            let row = row_owner
                .update(cx, |app, cx| {
                    let row = app
                        .display_rows
                        .get(index)
                        .filter(|_| tracking)
                        .map(Row::of);
                    let progress = row.map_or(1., |r| row_motion.read(cx).progress(r, now));
                    let prose = row.filter(|_| prose_motion).map(|row| ProseEntrance {
                        state: row_motion.clone(),
                        row,
                        frame: now,
                    });
                    let body = app.render_row(index, prose, window, cx);
                    // Measure at the resting position so the offset doesn't pull an offscreen
                    // paragraph into the opening snapshot.
                    if opening {
                        div().opacity(0.).child(body).into_any_element()
                    } else {
                        stage(body, progress)
                    }
                })
                .unwrap_or_else(|_| div().into_any_element());
            let positions = positions.clone();
            div()
                .w_full()
                .on_children_prepainted(move |bounds, _, _| {
                    if let Some(&b) = bounds.first() {
                        positions.borrow_mut().push((index, b));
                    }
                })
                .child(div().w_full().child(row))
                .into_any_element()
        })
        .size_full()
        .min_h_0();
        let weak = self.scroller.downgrade();
        let bounce = gpui_kit::base::ScrollBounce::new("transcript-scroll", &native, rows)
            .on_scroll(move |_, cx| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            });
        let list = div()
            .id("transcript")
            .role(accesskit::Role::Log)
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(bounce)
            .child(super::scroll::top_fade(
                native.clone(),
                cx.theme().background,
            ))
            .vertical_scrollbar(&native);
        div().size_full().child(list).when(tracking, |list| {
            list.on_children_prepainted(move |bounds, w, cx| {
                let Some(viewport) = bounds.first() else {
                    return;
                };
                let rows = &owner.read(cx).display_rows;
                let mut measured = self.positions.borrow_mut();
                measured.sort_unstable_by_key(|(i, _)| *i);
                measured.dedup_by_key(|(i, _)| *i);
                let visible = measured
                    .iter()
                    .filter(|(_, b)| {
                        b.size.height > Pixels::ZERO
                            && b.bottom() > viewport.top()
                            && b.top() < viewport.bottom()
                    })
                    .filter_map(|(i, b)| Some((Row::of(rows.get(*i)?), *b)))
                    .collect::<Vec<_>>();
                // The row callback and the scheduling decision sample the same frame.
                // Always paint the final, fully opaque frame before going idle.
                if motion.update(cx, |state, _| {
                    state.laid_out(&visible, *viewport, now, || ScrollGeometry {
                        top: -native.scroll_px_offset_for_scrollbar().y,
                        height: native.viewport_bounds().size.height
                            + native.max_offset_for_scrollbar().y,
                    })
                }) {
                    w.request_animation_frame();
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, DisplayRow, Duration, Entrance, FRESH_FOR, Instant, Pixels, Row, RowKind,
        ScrollGeometry, StepItem, Target, TimelineEntry, Uuid, point, px, size,
    };
    use fastvibe_app::presentation::MessagePart;

    fn entry(index: usize) -> TimelineEntry {
        TimelineEntry {
            run_id: Uuid::nil(),
            kind: RowKind::Message,
            index,
        }
    }

    fn viewport() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(800.), px(1200.)))
    }

    fn visible(index: usize) -> (Row, Bounds<Pixels>) {
        (
            Row::Entry(entry(index), 0),
            Bounds::new(
                point(px(0.), px(index as f32 * 20.)),
                size(px(200.), px(20.)),
            ),
        )
    }

    #[test]
    fn streaming_more_prose_or_work_preserves_the_first_entry_of_a_row() {
        let run_id = Uuid::nil();
        let part = |message| MessagePart { message, block: 0 };
        let message = |parts| Row::of(&DisplayRow::Message { run_id, parts });
        assert_eq!(message(vec![part(1)]), message(vec![part(1), part(2)]));
        let work = |items| Row::of(&DisplayRow::StepGroup { run_id, items });
        let first = StepItem::Thinking {
            run_id,
            message_index: 3,
            block_index: 1,
        };
        let tool = StepItem::Tool { run_id, index: 0 };
        assert_eq!(work(vec![first.clone()]), work(vec![first, tool]));
        assert_eq!(
            message(vec![part(4)]),
            work(vec![StepItem::ForwardedPrompt {
                run_id,
                part: part(4)
            }])
        );
    }

    #[test]
    fn opening_staggers_only_the_settled_viewport_and_scrolling_does_not_replay_it() {
        let now = Instant::now();
        let timeline: Vec<_> = (0..50).map(entry).collect();
        let mut state = Entrance::new(timeline.len());
        state.sync(&timeline, now, false);
        let rows: Vec<_> = (25..45).map(visible).collect();
        for (top, height) in [(0., 1200.), (500., 1200.), (500., 1600.)] {
            assert!(state.laid_out(&rows, viewport(), now, || ScrollGeometry {
                top: px(top),
                height: px(height),
            }));
            assert!(state.playing.is_empty());
        }
        assert!(state.laid_out(&rows, viewport(), now, || ScrollGeometry {
            top: px(500.),
            height: px(1600.),
        }));
        assert_eq!(state.playing.len(), 20);
        assert_eq!(state.playing[&Target::Row(rows[0].0)].starts, now);
        assert_eq!(
            state.playing[&Target::Row(rows[19].0)].starts,
            now + Duration::from_millis(160)
        );
        assert!(rows.windows(2).all(|pair| {
            let gap = state.playing[&Target::Row(pair[1].0)].starts
                - state.playing[&Target::Row(pair[0].0)].starts;
            !gap.is_zero() && gap <= Duration::from_millis(20)
        }));
        assert_eq!(state.progress(visible(2).0, now), 1.);
        let later = now + Duration::from_millis(480);
        state.sync(&timeline, later, false);
        assert!(!state.laid_out(&rows, viewport(), later, ScrollGeometry::default));
        assert!(!state.tracking());
        assert_eq!(state.progress(rows[19].0, later), 1.);
        let mut reopened = Entrance::new(timeline.len());
        assert!(reopened.laid_out(&rows[5..7], viewport(), later, ScrollGeometry::default));
        assert!(reopened.laid_out(&rows[5..7], viewport(), later, ScrollGeometry::default));
        assert_eq!(
            reopened.playing[&Target::Row(rows[6].0)].starts,
            later + Duration::from_millis(20)
        );
    }

    #[test]
    fn waiting_for_layout_is_bounded_even_for_an_empty_viewport() {
        let now = Instant::now();
        for empty in [false, true] {
            let mut state = Entrance::new(6);
            for i in 0..6 {
                let row = [visible(i)];
                let view = if empty { &row[..0] } else { &row[..] };
                state.laid_out(view, viewport(), now, || ScrollGeometry {
                    top: px(0.),
                    height: px(1200. + i as f32),
                });
                assert_eq!(state.settling.is_some(), i < 5);
            }
            assert_eq!(state.playing.len(), usize::from(!empty));
        }
    }

    #[test]
    fn history_schedules_the_visible_markdown_blocks_between_ordinary_rows() {
        use gpui_kit::base::text::MarkdownExtensions;
        use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
        let text = "开头\n\n- first\n  - nested\n- second\n\n> quote\n\n结尾";
        let extensions = MarkdownExtensions::default().decorate_blocks(|_, _, _, _| {
            panic!("decorating the rendered element must not run during parsing")
        });
        let blocks = parse_markdown(text, extensions.into()).unwrap();
        assert_eq!(blocks, parse_markdown(text, Default::default()).unwrap());
        let [
            first,
            BlockNode::List {
                children: items, ..
            },
            quote,
            last,
        ] = blocks.as_slice()
        else {
            panic!("expected paragraph, list, quote and final paragraph")
        };
        let [one, two] = items.as_slice() else {
            panic!("expected two top-level list items")
        };
        let offsets = [first, one, two, quote, last].map(|b| b.span().unwrap().start);
        assert!(text[offsets[1]..offsets[2]].contains("- nested"));

        let now = Instant::now();
        let mut state = Entrance::new(3);
        let rows = [visible(0), visible(1), visible(2)];
        let row = rows[1].0;
        let at = |top: f32| Bounds::new(point(px(0.), px(top)), size(px(200.), px(10.)));
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(100.)));
        let record = |state: &mut Entrance| {
            // A measurement can be repeated or delivered out of source order.
            let seen = state.measured.entry(row).or_default();
            for (&offset, top) in offsets.iter().zip([-10., -2., 16., 92., 100.]).rev() {
                seen.insert((0, offset), at(top));
            }
            seen.insert((0, offsets[2]), at(18.));
        };
        record(&mut state);
        assert!(state.laid_out(&rows, viewport, now, ScrollGeometry::default));
        state.sync(&[entry(0), entry(1), entry(2)], now, false);
        record(&mut state);
        assert!(state.laid_out(&rows, viewport, now, ScrollGeometry::default));
        let expected = [
            Target::Row(rows[0].0),
            Target::Block(row, 0, offsets[1]),
            Target::Block(row, 0, offsets[2]),
            Target::Block(row, 0, offsets[3]),
            Target::Row(rows[2].0),
        ];
        assert_eq!(state.playing.len(), expected.len());
        for (i, key) in expected.into_iter().enumerate() {
            assert_eq!(
                state.playing[&key].starts,
                now + Duration::from_millis(20 * i as u64)
            );
        }
        assert_eq!(state.progress(row, now), 1.);
        state.sync(&[entry(0), entry(1), entry(2)], now, true);
        assert!(!state.tracking());
    }

    #[test]
    fn live_blocks_rise_once_and_expired_offscreen_entries_show_immediately() {
        let now = Instant::now();
        let mut state = Entrance::new(1);
        let old = [visible(0)];
        state.laid_out(&old, viewport(), now, ScrollGeometry::default);
        state.laid_out(&old, viewport(), now, ScrollGeometry::default);
        let arrival = now + FRESH_FOR;
        let timeline = [entry(0), entry(1), entry(2)];
        state.sync(&timeline, arrival, false);
        let blocks = [visible(1), (Row::Entry(entry(1), 2), visible(2).1)];
        assert!(state.laid_out(&blocks, viewport(), arrival, ScrollGeometry::default));
        for &(row, _) in &blocks {
            let halfway = state.progress(row, arrival + Duration::from_millis(110));
            assert!(halfway > 0.5 && halfway < 1.);
        }
        let later = arrival + Duration::from_millis(300);
        state.sync(&timeline, later, false);
        assert!(!state.laid_out(&old, viewport(), later, ScrollGeometry::default));
        assert!(!state.laid_out(&blocks, viewport(), later, ScrollGeometry::default));
        assert_eq!(state.playing[&Target::Row(blocks[0].0)].starts, arrival);
        assert_eq!(state.progress(visible(2).0, arrival + FRESH_FOR), 1.);
        assert!(!state.laid_out(
            &[visible(2)],
            viewport(),
            arrival + FRESH_FOR,
            ScrollGeometry::default
        ));
    }

    #[test]
    fn reduced_motion_cancels_opening_and_skips_new_entries_received_while_enabled() {
        let now = Instant::now();
        let mut state = Entrance::new(0);
        let rows = [visible(0), visible(1)];
        state.laid_out(&rows, viewport(), now, ScrollGeometry::default);
        state.laid_out(&rows, viewport(), now, ScrollGeometry::default);
        state.sync(&[entry(0), entry(1)], now, true);
        state.sync(&[entry(0), entry(1)], now, false);
        assert!(!state.tracking());
        assert!(!state.laid_out(&rows, viewport(), now, ScrollGeometry::default));
        assert_eq!(state.progress(rows[0].0, now), 1.);
    }
}
