//! Semantic-status → theme-token mapping for the design guide's status-dot
//! system (`docs/kettu-design-reference.md` §2, §4.1). Raw hex values live
//! only in `theme.json` — the status triad rides the library's
//! `warning`/`info`/`success`/`danger` tokens, dark mode gets its brightened
//! variants by switching the whole theme, never by branching on hexes here.
use super::*;
use fastvibe_app::presentation::SessionStatus;
use fastvibe_core::harness::model::ToolKind;

/// The token a status renders in. `Idle` maps to the muted foreground, but
/// rows draw no dot for it at all — the color is a fallback for places that
/// must paint something (e.g. the transcript's run-status line).
pub(super) fn status_color(status: SessionStatus, cx: &gpui_kit::App) -> Hsla {
    let theme = cx.theme();
    match status {
        SessionStatus::WaitingForYou => theme.warning,
        SessionStatus::Running => theme.info,
        SessionStatus::Failed => theme.danger,
        SessionStatus::Idle => theme.muted_foreground,
    }
}

/// The 8px attention dot, the sidebar's only high-salience color.
pub(super) fn status_dot(status: SessionStatus, cx: &gpui_kit::App) -> Div {
    status_dot_sized(status, px(8.), cx)
}

pub(super) fn status_dot_sized(status: SessionStatus, size: Pixels, cx: &gpui_kit::App) -> Div {
    div()
        .size(size)
        .rounded_full()
        .flex_shrink_0()
        .bg(status_color(status, cx))
}

/// The same-color low-alpha wash behind tinted buttons (the Kettu permission
/// row's text-on-tint style: semantic text color over ~12% of itself).
pub(super) fn tint(color: Hsla, alpha: f32) -> Hsla {
    Hsla { a: alpha, ..color }
}

/// Soft elevation shadow for floating cards (composer, approval, question).
/// Radii are halved relative to CSS blur values per GPUI's Gaussian convention.
pub(super) fn card_shadow(cx: &gpui_kit::App) -> Vec<BoxShadow> {
    let alpha = if cx.theme().is_dark() { 0.28 } else { 0.05 };
    let ink = hsla(0., 0., 0., alpha);
    vec![
        BoxShadow::new(px(0.), px(2.), ink)
            .blur_radius(px(4.))
            .spread_radius(px(-1.)),
        BoxShadow::new(px(0.), px(1.), ink)
            .blur_radius(px(1.5))
            .spread_radius(px(0.)),
    ]
}

/// The hairline and shallow elevation shared by a tool tile, action and open card.
pub(super) fn tool_shadow(cx: &gpui_kit::App, opacity: f32) -> Vec<BoxShadow> {
    let theme = cx.theme();
    let mut layers = vec![
        BoxShadow::new(px(0.), px(0.), theme.sidebar_border.opacity(opacity))
            .spread_radius(px(0.5)),
    ];
    if !theme.is_dark() {
        layers.push(
            BoxShadow::new(px(0.), px(1.), Hsla::black().opacity(0.1 * opacity))
                .blur_radius(px(0.5))
                .spread_radius(px(-1.)),
        );
    }
    let alpha = if theme.is_dark() { 0.4 } else { 0.05 };
    layers.push(
        BoxShadow::new(px(0.), px(1.), Hsla::black().opacity(alpha * opacity)).blur_radius(px(1.)),
    );
    layers
}

/// Compact keycap chip (`Esc`, `↵`, `⌘K`) rendered inside buttons or search bars.
pub(super) fn kbd_chip(label: impl Into<SharedString>, cx: &gpui_kit::App) -> Div {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(crate::ui::tokens::RADIUS_SM)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_size(crate::ui::tokens::TEXT_MICRO)
        .line_height(px(14.))
        .font_family(cx.theme().mono_font_family.clone())
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

/// Compact status pill with a 6px dot and semantic wash (`● 等待回答`).
pub(super) fn status_pill(
    status: SessionStatus,
    label: impl Into<SharedString>,
    cx: &gpui_kit::App,
) -> Div {
    let color = status_color(status, cx);
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(tint(color, 0.12))
        .text_size(crate::ui::tokens::TEXT_CAPTION)
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(status_dot_sized(status, px(6.), cx))
        .child(label.into())
}

/// Real LobeHub colored glyph path for each harness driver.
pub(super) fn harness_icon_path(harness: HarnessId) -> (&'static str, bool) {
    let key = harness.key();
    if harness == HarnessId::ClaudeCode || key.contains("claude") {
        ("icons/harnesses/claude-color.svg", true)
    } else if harness == HarnessId::Codex || key.contains("codex") || key.contains("openai") {
        ("icons/harnesses/codex-color.svg", true)
    } else if key.contains("gemini") {
        ("icons/harnesses/gemini-color.svg", true)
    } else if key.contains("opencode") {
        ("icons/harnesses/opencode.svg", false)
    } else {
        ("icons/hugeicons/task.svg", false)
    }
}

/// Renders the harness brand mark using full-color SVG rasterization (`img`)
/// for multi-color LobeHub marks and themed monochrome SVG for single-color ones.
pub(super) fn harness_mark(harness: HarnessId, size: Pixels, cx: &gpui_kit::App) -> AnyElement {
    session_mark(harness, size, false, cx)
}

pub(super) fn session_mark(
    harness: HarnessId,
    size: Pixels,
    grayscale: bool,
    cx: &gpui_kit::App,
) -> AnyElement {
    let (path, is_color) = harness_icon_path(harness);
    if is_color {
        img(path)
            .grayscale(grayscale)
            .size(size)
            .flex_shrink_0()
            .rounded(px(3.5))
            .into_any_element()
    } else {
        app_icon(path)
            .size(size)
            .flex_shrink_0()
            .text_color(if grayscale {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            })
            .into_any_element()
    }
}

pub(super) fn step_icon_path(icon: &fastvibe_app::presentation::StepIcon) -> &'static str {
    use fastvibe_app::presentation::StepIcon;
    match icon {
        StepIcon::Tool(kind) => tool_icon_path(kind),
        StepIcon::ApprovalReview => "icons/hugeicons/security-check.svg",
        StepIcon::Thinking => "icons/hugeicons/thinking.svg",
        StepIcon::Delete => "icons/hugeicons/delete.svg",
        StepIcon::Move => "icons/hugeicons/move.svg",
        StepIcon::SwitchMode => "icons/hugeicons/repeat.svg",
    }
}

/// Monochrome glyph path for a tool category.
pub(super) fn tool_icon_path(kind: &ToolKind) -> &'static str {
    match kind {
        ToolKind::Command => "icons/hugeicons/command.svg",
        ToolKind::Read => "icons/hugeicons/file.svg",
        ToolKind::ListFiles => "icons/hugeicons/folder-open.svg",
        ToolKind::FileChange => "icons/hugeicons/file-edit.svg",
        ToolKind::Search => "icons/hugeicons/search.svg",
        ToolKind::Fetch => "icons/hugeicons/globe.svg",
        ToolKind::Agent => "icons/hugeicons/task.svg",
        ToolKind::Mcp | ToolKind::Other => "icons/hugeicons/wrench.svg",
        ToolKind::Image => "icons/hugeicons/image.svg",
    }
}

/// `1m 04s`-style elapsed time. Monospaced digits by the caller: the seconds
/// column must not jitter while it ticks.
pub(super) fn elapsed_label(started_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(started_ms) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The `gpui_kit::*` glob can shadow Rust's `#[test]` with GPUI's macro,
    // so this module names the built-in attribute in full.
    #[::core::prelude::v1::test]
    fn elapsed_formats_minutes_and_seconds() {
        assert_eq!(elapsed_label(0, 45_000), "45s");
        assert_eq!(elapsed_label(0, 64_000), "1m04s");
        assert_eq!(elapsed_label(0, 754_000), "12m34s");
        // A clock that jumped backwards must not explode the label.
        assert_eq!(elapsed_label(10_000, 5_000), "0s");
    }
}
