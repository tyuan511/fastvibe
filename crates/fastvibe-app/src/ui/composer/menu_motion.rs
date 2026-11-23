//! The composer menus reveal a fixed-size list from the corner nearest their trigger.
use super::*;
use gpui_kit::base::{
    POPUP_PRIORITY, Positioner,
    motion::{Easing, Transition, TransitionState},
};

#[derive(IntoElement)]
pub(super) struct ComposerMenus(pub WeakEntity<App>);

impl RenderOnce for ComposerMenus {
    fn render(self, window: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let mut layer = div().absolute().size_0();
        if let Ok((add, approval)) = self.0.update(cx, |app, cx| {
            (
                app.add_menu_popup(window, cx),
                app.approval_popup(window, cx),
            )
        }) {
            layer = layer.children(add).children(approval);
        }
        layer
    }
}

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub panel: Bounds<Pixels>,
    pub trigger: Bounds<Pixels>,
    pub above: bool,
    pub wide: bool,
}

impl Placement {
    fn radius(self) -> Pixels {
        px(if self.wide && self.above { 16. } else { 10. })
    }

    fn reveal(self, progress: f32) -> Bounds<Pixels> {
        let bounds = self.panel;
        let width = bounds.size.width;
        let height = bounds.size.height;
        let from_left =
            (self.trigger.left() - bounds.left()).clamp(px(0.), (width - px(1.)).max(px(0.)));
        let from_top = if self.above {
            (height - self.trigger.size.height).clamp(px(0.), (height - px(1.)).max(px(0.)))
        } else {
            px(0.)
        };
        let from_bottom = if self.above {
            px(0.)
        } else {
            (height - px(12.)).max(px(0.))
        };
        // The open clip extends beyond the panel to leave room for its shadow.
        let outside = px(if self.wide && self.above { 2. } else { 40. });
        let inset = |from: Pixels| (from - (from + outside) * progress).max(px(0.));
        let left = inset(from_left);
        let top = inset(from_top);
        Bounds::new(
            bounds.origin + point(left, top),
            size(width - left, height - top - inset(from_bottom)),
        )
    }
}

#[derive(Clone)]
pub(super) struct Face {
    pub placement: Placement,
    pub scroll: ScrollHandle,
    /// Top and height in the unscrolled panel, including its padding and separators.
    pub active: (Pixels, Pixels),
    pub highlighted: bool,
}

pub(super) struct Frame {
    face: Face,
    open: bool,
    progress: f32,
    opacity: f32,
    row_progress: f32,
    fill_top: Pixels,
    fill_alpha: f32,
}

/// The same clocks survive a change of direction, including reopening during dismissal.
#[derive(Default)]
struct MenuMotion {
    last: Option<Face>,
    reveal: TransitionState<f32>,
    contents: TransitionState<f32>,
    rows: TransitionState<f32>,
    highlight: TransitionState<f32>,
    position: TransitionState<Pixels>,
}

fn curve(ms: u64, x1: f32, y1: f32, x2: f32, y2: f32) -> Transition {
    Transition::new(Duration::from_millis(ms)).easing(Easing::CubicBezier { x1, y1, x2, y2 })
}

impl MenuMotion {
    fn frame(
        &mut self,
        face: Option<Face>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Option<Frame> {
        let open = face.is_some();
        let previous_highlight = self.last.as_ref().is_some_and(|f| f.highlighted);
        if self.last.is_none() {
            face.as_ref()?;
            for channel in [&self.reveal, &self.contents, &self.rows, &self.highlight] {
                channel.sample(0., Transition::new(Duration::ZERO), w, cx);
            }
        }
        if let Some(face) = face {
            self.last = Some(face);
        }
        let face = self.last.as_ref()?;
        let target = f32::from(open);
        let reveal = if open {
            curve(380, 0.32, 0.72, 0., 1.)
        } else {
            curve(260, 0.4, 0., 0.2, 1.)
        };
        let progress = self.reveal.sample(target, reveal, w, cx).value;
        let ink = if open {
            Transition::new(Duration::from_millis(220))
                .delay(Duration::from_millis(100))
                .easing(Easing::EaseOut)
        } else {
            Transition::new(Duration::from_millis(120)).easing(Easing::EaseIn)
        };
        let opacity = self.contents.sample(target, ink, w, cx).value;
        if !open && progress <= 0. && opacity <= 0. {
            self.last = None;
            return None;
        }
        let slide = if open {
            curve(360, 0.22, 1., 0.36, 1.).delay(Duration::from_millis(60))
        } else {
            Transition::new(Duration::ZERO)
        };
        let row_progress = self.rows.sample(target, slide, w, cx).value;
        let fill_alpha = self
            .highlight
            .sample(
                f32::from(face.highlighted),
                Transition::new(Duration::from_millis(160)).easing(Easing::EaseOut),
                w,
                cx,
            )
            .value;
        let glide = if previous_highlight && face.highlighted {
            190
        } else {
            0
        };
        let fill_top = self
            .position
            .sample(face.active.0, curve(glide, 0.25, 1., 0.3, 1.), w, cx)
            .value;
        Some(Frame {
            face: face.clone(),
            open,
            progress,
            opacity,
            row_progress,
            fill_top,
            fill_alpha,
        })
    }
}

impl Frame {
    pub fn sample(
        id: ElementId,
        face: Option<Face>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Option<Self> {
        window
            .use_keyed_state(id, cx, |_, _| MenuMotion::default())
            .update(cx, |state, cx| state.frame(face, window, cx))
    }

    pub fn list(&self, id: &'static str) -> Stateful<Div> {
        let list = div().id(id).w_full().p(px(4.));
        if self.open {
            list.max_h(self.face.placement.panel.size.height)
                .overflow_y_scroll()
                .track_scroll(&self.face.scroll)
        } else {
            // A closing list is paint-only. Preserve its scroll position as focus moves on.
            list.relative().top(self.face.scroll.offset().y)
        }
    }

    pub fn row_offset(&self) -> Pixels {
        px(if self.face.placement.above { 4. } else { -4. }) * (1. - self.row_progress)
    }

    pub fn popup(self, panel: Stateful<Div>, cx: &gpui_kit::App) -> AnyElement {
        let place = self.face.placement;
        let visible = place.reveal(self.progress);
        let top = self.fill_top;
        let height = self.face.active.1;
        let scroll = self.face.scroll.clone();
        let highlight = palette::tint(
            cx.theme().accent,
            if cx.theme().is_dark() { 0.08 } else { 0.06 },
        );
        let active_color = highlight.opacity(self.fill_alpha);
        let contents = div()
            .absolute()
            .left(place.panel.left() - visible.left())
            .top(place.panel.top() - visible.top())
            .w(place.panel.size.width)
            .h(place.panel.size.height)
            .overflow_hidden()
            .opacity(self.opacity)
            .child(
                div()
                    .relative()
                    .size_full()
                    .when(self.fill_alpha > 0., |d| {
                        d.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, w, _| {
                                    let fill_bounds = Bounds::new(
                                        bounds.origin + point(px(4.), top + scroll.offset().y),
                                        size((bounds.size.width - px(8.)).max(px(0.)), height),
                                    );
                                    w.paint_quad(
                                        fill(fill_bounds, active_color).corner_radii(px(6.)),
                                    );
                                },
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                    })
                    .child(panel),
            );
        let radius = px(6.) + (place.radius() - px(6.)) * self.progress;
        let skin = div()
            .relative()
            .w(visible.size.width)
            .h(visible.size.height)
            .rounded(radius)
            .bg(cx.theme().popover)
            .overflow_hidden()
            .when(place.wide && place.above, |d| {
                d.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), cx.theme().sidebar_border)
                        .spread_radius(px(0.5)),
                    BoxShadow::new(px(0.), px(1.), palette::tint(cx.theme().overlay, 0.04))
                        .blur_radius(px(1.)),
                ])
            })
            .when(!(place.wide && place.above), |d| d.shadow_lg())
            .child(contents)
            .when(self.open && place.above && place.wide, |d| {
                let scroll = self.face.scroll;
                let surface = cx.theme().popover;
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            if scroll.max_offset().y + scroll.offset().y > px(2.) {
                                w.paint_quad(
                                    fill(
                                        bounds,
                                        linear_gradient(
                                            180.,
                                            linear_color_stop(surface.alpha(0.), 0.),
                                            linear_color_stop(surface, 0.9),
                                        ),
                                    )
                                    .corner_radii(Corners {
                                        bottom_left: radius,
                                        bottom_right: radius,
                                        ..Default::default()
                                    }),
                                );
                            }
                        },
                    )
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(28.).min(visible.size.height)),
                )
            });
        deferred(
            Positioner::corner(Anchor::TopLeft, visible.origin)
                .margin(px(0.))
                .when(self.open, |p| p.occlude())
                .child(skin),
        )
        .with_priority(if self.open {
            POPUP_PRIORITY
        } else {
            POPUP_PRIORITY - 1
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Pixels, Placement, point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn near(a: Pixels, b: Pixels) {
        assert!((a - b).abs() < px(0.001), "{a:?} != {b:?}");
    }

    #[test]
    fn wide_menu_reveals_the_fixed_list_toward_its_upper_left() {
        let panel = rect(40., 60., 360., 200.);
        let p = Placement {
            panel,
            trigger: rect(52., 280., 28., 28.),
            above: true,
            wide: true,
        };
        let start = p.reveal(0.);
        near(start.left(), px(52.));
        near(start.size.height, px(28.));
        near(start.bottom(), panel.bottom());
        let mid = p.reveal(0.5);
        near(mid.left(), panel.left() + px(5.));
        near(mid.top(), panel.top() + px(85.));
        near(mid.right(), panel.right());
        near(mid.bottom(), panel.bottom());
        assert_eq!(p.reveal(1.), panel);
    }

    #[test]
    fn menu_below_uses_twelve_pixel_strip_and_clamps_an_offscreen_trigger() {
        let panel = rect(42., 80., 190., 130.);
        let p = Placement {
            panel,
            trigger: rect(300., 42., 28., 28.),
            above: false,
            wide: false,
        };
        let start = p.reveal(0.);
        near(start.top(), panel.top());
        near(start.size.height, px(12.));
        near(start.size.width, px(1.));
        near(start.right(), panel.right());
        let mid = p.reveal(0.5);
        near(mid.top(), panel.top());
        near(mid.bottom(), panel.bottom() - px(39.));
        assert_eq!(p.reveal(1.), panel);
    }

    #[test]
    fn a_sliver_of_space_stays_inside_the_pane_throughout_reveal() {
        let panel = rect(150., 120., 0.75, 0.5);
        for above in [true, false] {
            let p = Placement {
                panel,
                trigger: rect(300., 400., 28., 28.),
                above,
                wide: false,
            };
            for t in [0., 0.5, 1.] {
                assert_eq!(p.reveal(t), panel);
            }
        }
    }
}
