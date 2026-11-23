//! Tool detail previews measure wrapped native content at the pane's actual width.
use super::*;
use gpui_kit::base::motion::{Easing, Transition, TransitionState};
use gpui_kit::component::FocusableExt;

const HEIGHT_SLACK: Pixels = px(24.);
const HEIGHT_TRANSITION: Duration = Duration::from_millis(180);
const ROW_HEIGHT: Pixels = px(20.);

fn rows_for_height(height: Pixels) -> usize {
    ((height + HEIGHT_SLACK) / ROW_HEIGHT) as usize + 1
}

#[derive(Clone, Copy)]
pub(in crate::ui) enum PreviewKind {
    Command,
    Thought,
    Result,
    Diff,
    Plan,
}
impl PreviewKind {
    fn height(self) -> f32 {
        match self {
            Self::Command => 200.,
            Self::Thought => 180.,
            Self::Result | Self::Plan => 320.,
            Self::Diff => 480.,
        }
    }

    fn label(self, expanded: bool) -> &'static str {
        match (self, expanded) {
            (Self::Command, false) => "显示完整命令",
            (Self::Command, true) => "收起命令",
            (Self::Thought, false) => "展开完整思考",
            (Self::Thought, true) => "收起思考内容",
            (Self::Result, false) => "显示完整结果",
            (Self::Result, true) => "收起结果",
            (Self::Diff, false) => "展开完整差异",
            (Self::Diff, true) => "收起差异",
            (Self::Plan, false) => "查看完整计划",
            (Self::Plan, true) => "收起计划正文",
        }
    }

    // Fixed-height rows beyond this count are already known to be too tall.
    fn preview_rows(self, count: usize) -> Option<usize> {
        let first_overflow = rows_for_height(px(self.height()));
        (count >= first_overflow).then_some(first_overflow)
    }
}

#[derive(Default)]
struct PreviewState {
    full_height: Option<Pixels>,
    has_limit: bool,
    motion: TransitionState<Pixels>,
}

impl PreviewState {
    fn tall(&self, limit: Pixels, prefix: Option<usize>) -> bool {
        prefix.is_some()
            || self
                .full_height
                .is_some_and(|height| height > limit + HEIGHT_SLACK)
    }

    fn target(&self, limit: Pixels, tall: bool, expanded: bool) -> Option<Pixels> {
        if !tall {
            return None;
        }
        if expanded {
            // An unmounted open card can lay out naturally. When the reader opens
            // a prefix we've already drawn, hold it until the full body is measured.
            self.full_height.or_else(|| self.has_limit.then_some(limit))
        } else {
            Some(limit)
        }
    }

    fn record_height(
        &mut self,
        height: Pixels,
        limit: Pixels,
        prefix: Option<usize>,
        expanded: bool,
    ) -> bool {
        let was_tall = self.tall(limit, prefix);
        let previous = self.target(limit, was_tall, expanded);
        self.full_height = Some(height);
        let tall = self.tall(limit, prefix);
        tall != was_tall || self.target(limit, tall, expanded) != previous
    }

    fn sample(
        &mut self,
        target: Option<Pixels>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Option<Pixels> {
        let Some(target) = target else {
            if std::mem::take(&mut self.has_limit) {
                self.motion = TransitionState::default();
            }
            return None;
        };
        self.has_limit = true;
        Some(
            self.motion
                .sample(
                    target,
                    Transition::new(HEIGHT_TRANSITION).easing(Easing::CubicBezier {
                        x1: 0.16,
                        y1: 1.,
                        x2: 0.3,
                        y2: 1.,
                    }),
                    w,
                    cx,
                )
                .value,
        )
    }
}

type PreviewBody = Box<dyn FnOnce(Option<usize>, &gpui_kit::App) -> AnyElement>;

#[derive(IntoElement)]
pub(in crate::ui) struct DetailPreview {
    key: SharedString,
    kind: PreviewKind,
    owner: WeakEntity<App>,
    scroller: Entity<TranscriptScroll>,
    expanded: bool,
    prefix: Option<usize>,
    body: PreviewBody,
}

impl App {
    pub(in crate::ui) fn detail_preview(
        &self,
        key: &str,
        kind: PreviewKind,
        content: impl IntoElement,
        cx: &Context<Self>,
    ) -> DetailPreview {
        let content = content.into_any_element();
        self.detail_preview_rows(key, kind, 0, move |_, _| content, cx)
    }

    pub(in crate::ui) fn detail_preview_rows(
        &self,
        key: &str,
        kind: PreviewKind,
        count: usize,
        body: impl FnOnce(Option<usize>, &gpui_kit::App) -> AnyElement + 'static,
        cx: &Context<Self>,
    ) -> DetailPreview {
        DetailPreview {
            key: key.to_owned().into(),
            kind,
            owner: cx.weak_entity(),
            scroller: self.scroller.clone(),
            expanded: self.expanded_details.contains(key),
            prefix: kind.preview_rows(count),
            body: Box::new(body),
        }
    }
}

impl RenderOnce for DetailPreview {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let id = ElementId::from(self.key.clone());
        let limit = px(self.kind.height());
        let state = w.use_keyed_state((id.clone(), "detail-height"), cx, |_, _| {
            PreviewState::default()
        });
        let (tall, height) = state.update(cx, |state, cx| {
            let tall = state.tall(limit, self.prefix);
            let target = if self.expanded && cx.reduce_motion() {
                None
            } else {
                state.target(limit, tall, self.expanded)
            };
            let height = state.sample(target, w, cx);
            let pending =
                (!self.expanded && state.full_height.is_none()).then_some(limit + HEIGHT_SLACK);
            (tall, height.or(pending))
        });
        let clamped = tall && !self.expanded;
        // While closing, keep the rows still in the animated clip and release the rest.
        // Wrapped rows can only be taller than the budget's single-line estimate.
        let prefix = self
            .prefix
            .and_then(|_| height.filter(|_| clamped).map(rows_for_height));
        let content = (self.body)(prefix, cx);
        let surface = cx.theme().popover;
        let clip = div()
            .relative()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .when_some(height, |clip, height| clip.max_h(height))
            .child(div().min_w_0().w_full().flex_shrink_0().child(content))
            .when(prefix.is_none(), |clip| {
                clip.on_children_prepainted(move |bounds, w, cx| {
                    let Some(body) = bounds.first() else { return };
                    let height = body.size.height;
                    if state.read(cx).full_height != Some(height) {
                        let state = state.clone();
                        let scroller = self.scroller.clone();
                        w.defer(cx, move |_, cx| {
                            let changed = state.update(cx, |state, cx| {
                                let changed =
                                    state.record_height(height, limit, self.prefix, self.expanded);
                                if changed {
                                    cx.notify();
                                }
                                changed
                            });
                            if changed {
                                scroller
                                    .update(cx, |s, cx| s.remeasure_items(0..s.item_count(), cx));
                            }
                        });
                    }
                })
            })
            .when(clamped, |clip| {
                clip.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(56.))
                        .bg(linear_gradient(
                            0.,
                            linear_color_stop(surface, 0.),
                            linear_color_stop(surface.alpha(0.), 1.),
                        )),
                )
            });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(clip)
            .when(tall, |body| {
                let label = self.kind.label(self.expanded);
                body.child(
                    Button::new((id, "disclose"))
                        .focus_ring(false)
                        .xsmall()
                        .ghost()
                        .compact()
                        .mt(px(4.))
                        .when(matches!(self.kind, PreviewKind::Diff), |b| {
                            b.mx(px(8.)).mb(px(4.))
                        })
                        .h(px(22.))
                        .px(px(6.))
                        .text_color(cx.theme().muted_foreground)
                        .accessibility_label(label)
                        .child(tokens::button_label(label, tokens::TEXT_CAPTION))
                        .on_click(move |_, _, cx| {
                            let _ = self
                                .owner
                                .update(cx, |app, cx| app.toggle_step(&self.key, cx));
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{PreviewKind, PreviewState, px, rows_for_height};
    #[test]
    fn a_single_extra_code_line_fits_before_the_height_disclosure_is_needed() {
        assert_eq!(PreviewKind::Diff.preview_rows(25), None);
        assert_eq!(PreviewKind::Diff.preview_rows(26), Some(26));
        assert_eq!(PreviewKind::Result.preview_rows(17), None);
        assert_eq!(PreviewKind::Result.preview_rows(18), Some(18));
        assert_eq!(PreviewKind::Command.preview_rows(11), None);
        assert_eq!(PreviewKind::Command.preview_rows(12), Some(12));
        assert_eq!(rows_for_height(px(600.)), 32);
    }

    #[test]
    fn opening_a_prefix_waits_for_full_height_but_an_already_expanded_card_can_mount_open() {
        let limit = px(200.);
        let mut state = PreviewState::default();
        assert!(state.tall(limit, Some(12)));
        assert_eq!(state.target(limit, true, false), Some(limit));
        assert_eq!(state.target(limit, true, true), None);
        state.has_limit = true;
        assert_eq!(state.target(limit, true, true), Some(limit));
        state.full_height = Some(px(600.));
        assert_eq!(state.target(limit, true, true), Some(px(600.)));
        assert_eq!(state.target(limit, true, false), Some(limit));
    }

    #[test]
    fn current_wrapped_height_decides_if_a_detail_can_be_expanded() {
        let limit = px(320.);
        let mut state = PreviewState::default();
        assert!(!state.record_height(px(330.), limit, None, false));
        assert!(state.record_height(px(345.), limit, None, false));
        assert!(state.tall(limit, None));
        assert!(!state.record_height(px(520.), limit, None, false));
        assert_eq!(state.target(limit, true, true), Some(px(520.)));
        assert!(state.record_height(px(600.), limit, None, true));
        assert!(state.record_height(px(344.), limit, None, false));
        assert!(!state.tall(limit, None));
        assert_eq!(state.target(limit, false, false), None);
    }
}
