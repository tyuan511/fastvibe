//! Layout measurements are in CSS-equivalent logical units. Native chrome
//! and the OS window bounds are already in screen points.
use fastvibe_app::presentation::TextSize;
use gpui_kit::{Div, Pixels, Styled, div};

pub(crate) const DESKTOP_SCALE: f32 = 1.1;
pub(crate) const fn ui_px(logical: f32) -> Pixels {
    gpui_kit::px(logical * DESKTOP_SCALE)
}
pub(crate) fn logical_width(width: Pixels) -> f32 {
    f32::from(width) / DESKTOP_SCALE
}

/// Both main composers use the same 40svh / 24rem ceiling as Kettu's prompt editor.
pub(crate) fn draft_height_limit(window_height: Pixels) -> Pixels {
    (window_height * 0.4).min(ui_px(384.))
}

/// AppKit keeps its three traffic lights at their native width when content zooms.
pub(crate) fn corner_tools_x() -> Pixels {
    ui_px(20. + 16.) + gpui_kit::px(52.)
}

#[derive(Clone, Copy)]
pub(crate) struct ChatColumn {
    pub(crate) gutter: Pixels,
    pub(crate) max_width: Pixels,
}

impl ChatColumn {
    pub(crate) fn conversation(size: TextSize) -> Self {
        Self {
            gutter: ui_px(32.),
            max_width: ui_px(size.column()),
        }
    }
    pub(crate) fn welcome(pane_width: Pixels) -> Self {
        Self {
            gutter: ui_px(if pane_width <= ui_px(600.) { 12. } else { 24. }),
            max_width: ui_px(672.),
        }
    }
    pub(crate) fn content_width(self, pane: Pixels) -> Pixels {
        (pane - self.gutter * 2.).clamp(ui_px(0.), self.max_width)
    }
    pub(crate) fn inset(self, pane: Pixels) -> Pixels {
        ((pane - self.content_width(pane)) / 2.).max(ui_px(0.))
    }
    pub(crate) fn wrap(self) -> Div {
        div()
            .w_full()
            .min_w_0()
            .max_w(self.max_width + self.gutter * 2.)
            .mx_auto()
            .px(self.gutter)
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatColumn, TextSize, draft_height_limit, ui_px as px};

    #[test]
    fn long_draft_tracks_the_window_and_stops_at_24_rem_at_desktop_zoom() {
        for (height, cap) in [(600., 240.), (775., 310.), (960., 384.), (1400., 384.)] {
            assert!((draft_height_limit(px(height)) - px(cap)).abs() < px(0.001));
        }
    }
    #[test]
    fn thread_and_composer_share_the_same_content_and_outline_insets_at_every_size() {
        for (size, max) in [
            (TextSize::Small, 584.),
            (TextSize::Default, 632.),
            (TextSize::Large, 680.),
        ] {
            let column = ChatColumn::conversation(size);
            for (pane, content) in [(300., 236.), (max + 64., max), (1100., max)] {
                assert!((column.content_width(px(pane)) - px(content)).abs() < px(0.001));
                assert!((column.inset(px(pane)) * 2. + px(content) - px(pane)).abs() < px(0.001));
            }
            assert_eq!(column.content_width(px(50.)), px(0.));
        }
        assert_eq!(ChatColumn::welcome(px(600.)).gutter, px(12.));
        assert_eq!(ChatColumn::welcome(px(601.)).gutter, px(24.));
    }
}
