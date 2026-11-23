//! Place composer menus inside the nearest clipping pane, in window coordinates.
use super::*;

actions!(composer_menu, [TabForward, TabBack]);

pub(super) fn bind_keys(cx: &mut gpui_kit::App) {
    for menu in ["ComposerAddMenu", "ComposerApprovalMenu"] {
        cx.bind_keys([
            KeyBinding::new("tab", TabForward, Some(menu)),
            KeyBinding::new("shift-tab", TabBack, Some(menu)),
        ]);
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::ui) struct ComposerBounds {
    pub(super) card: Bounds<Pixels>,
    pub(super) frame: Bounds<Pixels>,
}

impl ComposerBounds {
    pub(super) fn menu(self, natural: Pixels) -> Option<Bounds<Pixels>> {
        self.place(self.card, self.card.size.width, natural, true)
    }

    pub(super) fn approval(
        self,
        button: Bounds<Pixels>,
        natural: Pixels,
    ) -> Option<Bounds<Pixels>> {
        self.place(button, px(392.), natural, false)
    }

    fn place(
        self,
        anchor: Bounds<Pixels>,
        width: Pixels,
        natural: Pixels,
        wide: bool,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.frame.dilate(-px(8.));
        if !anchor.intersects(&self.frame)
            || frame.size.width <= px(0.)
            || frame.size.height <= px(0.)
        {
            return None;
        }
        let width = width.min(frame.size.width);
        let above_gap = if wide { px(6.) } else { px(0.) };
        let above = (anchor.top() - above_gap - frame.top()).max(px(0.));
        let below = (frame.bottom() - anchor.bottom() - px(8.)).max(px(0.));
        let preferred = if wide { natural.min(px(160.)) } else { natural };
        let up = above >= preferred || above >= below;
        let height = natural.min(if up { above } else { below });
        if height <= px(0.) || width <= px(0.) {
            return None;
        }
        let left = anchor
            .left()
            .clamp(frame.left(), (frame.right() - width).max(frame.left()));
        let top = if up {
            anchor.top() - above_gap - height
        } else {
            anchor.bottom() + px(8.)
        };
        Some(Bounds::new(
            point(
                left,
                top.clamp(frame.top(), (frame.bottom() - height).max(frame.top())),
            ),
            size(width, height),
        ))
    }
}
