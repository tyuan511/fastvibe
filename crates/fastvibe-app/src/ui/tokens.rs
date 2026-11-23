//! Shared UI design tokens for typography, icons, radii, spacing, and control heights.
//!
//! All tokens use `ui_px` logical pixels (scaled by `DESKTOP_SCALE`) so they stay
//! consistent with rem-based GPUI Kit components.
//!
//! Note on `gpui_kit::component::Button`:
//! `Button::render` sets `.button_text_size(self.size)`, `.gap_1()/.gap_2()`, and
//! `.justify_center()` on its internal `content` container, which shadows `.text_size()`,
//! `.gap()`, and `.justify_start()` called directly on `Button`. Always apply custom
//! text sizes, gaps, and alignment on the button's child container via `button_label` or
//! `button_row`.

#![allow(dead_code)]
use super::*;

pub(in crate::ui) const TEXT_MICRO: Pixels = px(11.);
pub(in crate::ui) const TEXT_CAPTION: Pixels = px(12.);
pub(in crate::ui) const TEXT_BODY: Pixels = px(13.);
pub(in crate::ui) const TEXT_TITLE: Pixels = px(14.);
pub(in crate::ui) const TEXT_SUBHEADING: Pixels = px(16.);
pub(in crate::ui) const TEXT_HEADING: Pixels = px(20.);
pub(in crate::ui) const TEXT_DISPLAY: Pixels = px(24.);

pub(in crate::ui) const ICON_XS: Pixels = px(12.);
pub(in crate::ui) const ICON_SM: Pixels = px(14.);
pub(in crate::ui) const ICON_MD: Pixels = px(16.);
pub(in crate::ui) const ICON_LG: Pixels = px(20.);

pub(in crate::ui) const RADIUS_SM: Pixels = px(4.);
pub(in crate::ui) const RADIUS_MD: Pixels = px(6.);
pub(in crate::ui) const RADIUS_LG: Pixels = px(8.);
pub(in crate::ui) const RADIUS_XL: Pixels = px(12.);

pub(in crate::ui) const CONTROL_XS: Pixels = px(24.);
pub(in crate::ui) const CONTROL_SM: Pixels = px(28.);
pub(in crate::ui) const CONTROL_MD: Pixels = px(30.);
pub(in crate::ui) const CONTROL_LG: Pixels = px(36.);

pub(in crate::ui) const BAR_GAP: Pixels = px(6.);

/// Text child for a `Button` with an explicit font size that cannot be shadowed by
/// `gpui_kit::component::Button`'s internal `button_text_size`.
pub(in crate::ui) fn button_label(text: impl Into<SharedString>, size: Pixels) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(size)
        .font_weight(FontWeight::NORMAL)
        .child(text.into())
}

/// Flex row child for a `Button` with explicit text size and gap that cannot be
/// shadowed by `gpui_kit::component::Button`'s internal content container.
pub(in crate::ui) fn button_row(size: Pixels, gap: Pixels) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(gap)
        .text_size(size)
        .font_weight(FontWeight::NORMAL)
}
