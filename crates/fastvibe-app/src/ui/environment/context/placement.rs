use super::*;

pub(super) const GAP: Pixels = px(8.);

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::ui::environment) struct ContextAnchor {
    pub(super) trigger: Bounds<Pixels>,
    pub(super) pane: Bounds<Pixels>,
}

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub(super) boundary: Bounds<Pixels>,
    pub(super) viewport: Size<Pixels>,
}

impl ContextAnchor {
    pub(super) fn placement(self) -> Option<Placement> {
        let boundary = self.pane.dilate(-GAP);
        if !self.trigger.intersects(&self.pane) || boundary.size.width <= px(0.) {
            return None;
        }
        let width = px(320.).min(boundary.size.width);
        let height = self.trigger.top().min(boundary.bottom()) - GAP - boundary.top();
        (height > px(0.)).then(|| Placement {
            boundary,
            viewport: size(width, height),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ContextAnchor;
    use crate::layout::ui_px as px;
    use gpui_kit::{Bounds, Pixels, point, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn context_uses_only_the_space_above_the_button_in_its_pane() {
        let anchor = ContextAnchor {
            pane: rect(420., 220., 540., 380.),
            trigger: rect(841., 559., 85., 26.),
        };
        let panel = anchor.placement().unwrap();
        assert_eq!(panel.viewport.width, px(320.));
        assert!((panel.viewport.height - px(323.)).abs() < px(0.01));
        assert!((panel.boundary.left() - px(428.)).abs() < px(0.01));
        assert!((panel.boundary.top() - px(228.)).abs() < px(0.01));
        let moved = ContextAnchor {
            trigger: rect(841., 507., 85., 26.),
            ..anchor
        };
        assert!((moved.placement().unwrap().viewport.height - px(271.)).abs() < px(0.01));
    }

    #[test]
    fn context_caps_width_in_a_split_and_has_no_room_above_a_clipped_trigger() {
        let pane = rect(223., 113., 266., 252.);
        let anchor = ContextAnchor {
            pane,
            trigger: rect(354., 314., 90., 26.),
        };
        let panel = anchor.placement().unwrap();
        assert!((panel.viewport.width - px(250.)).abs() < px(0.01));
        assert!((panel.viewport.height - px(185.)).abs() < px(0.01));
        assert!(
            ContextAnchor {
                trigger: rect(354., 123., 90., 26.),
                pane
            }
            .placement()
            .is_none()
        );
        assert!(
            ContextAnchor {
                trigger: rect(524., 314., 90., 26.),
                pane
            }
            .placement()
            .is_none()
        );
    }
}
