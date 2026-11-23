mod assets;
mod layout;
mod ui;

use gpui_kit::component::{Theme, TitleBar, theme::ThemeSet};
use gpui_kit::*;

/// Native semantic tokens for the desktop shell and conversation surfaces.
const THEME_JSON: &str = include_str!("../theme.json");

/// Installs the FastVibe light/dark themes and follows the system appearance,
/// so the sidebar's selected-row fill and every other token come from this
/// file instead of the library defaults.
fn apply_app_theme(cx: &mut App) {
    let Ok(set) = serde_json::from_str::<ThemeSet>(THEME_JSON) else {
        eprintln!("failed to parse theme.json; falling back to library defaults");
        return;
    };
    Theme::update(cx, |theme| {
        theme.focus_ring = false;
        for mut config in set.themes {
            config.font_size = config.font_size.map(|n| n * layout::DESKTOP_SCALE);
            config.mono_font_size = config.mono_font_size.map(|n| n * layout::DESKTOP_SCALE);
            config.radius = config
                .radius
                .map(|r| (r as f32 * layout::DESKTOP_SCALE).round() as usize);
            config.radius_lg = config
                .radius_lg
                .map(|r| (r as f32 * layout::DESKTOP_SCALE).round() as usize);
            if config.mode.is_dark() {
                theme.dark_theme = std::rc::Rc::new(config);
            } else {
                theme.light_theme = std::rc::Rc::new(config);
            }
        }
    });
    Theme::sync_system_appearance(None, cx);
}

fn main() {
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(|cx| {
            cx.text_system()
                .add_fonts(vec![
                    std::borrow::Cow::Borrowed(include_bytes!(
                        "../assets/fonts/inter/Inter[opsz,wght].ttf"
                    )),
                    std::borrow::Cow::Borrowed(include_bytes!(
                        "../assets/fonts/sourceserif4/SourceSerif4[opsz,wght].ttf"
                    )),
                    std::borrow::Cow::Borrowed(include_bytes!(
                        "../assets/fonts/jetbrainsmono/JetBrainsMono[wght].ttf"
                    )),
                ])
                .expect("register bundled interface fonts");
            gpui_kit::init(cx);
            ui::bind_composer_keys(cx);
            apply_app_theme(cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(size(px(1280.), px(820.)), cx)),
                window_min_size: Some(size(px(960.), px(600.))),
                titlebar: Some(TitlebarOptions {
                    traffic_light_position: Some(point(
                        px((20. * layout::DESKTOP_SCALE).round()),
                        px((18. * layout::DESKTOP_SCALE - 6.).round()),
                    )),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(window_options, cx, |window, cx| {
                cx.new(|cx| ui::App::new(window, cx))
            })
            .expect("failed to open FastVibe window");
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::ThemeMode;

    /// The file must stay parseable in GPUI Kit's `ThemeSet` format and keep
    /// both appearances; the pins guard the design guide's values — the
    /// sidebar's selected-row fill and the status triad (`docs/
    /// kettu-design-reference.md` §2.2) — against silent drift.
    // The `gpui_kit::*` glob can shadow Rust's `#[test]` with GPUI's macro,
    // so this module names the built-in attribute in full.
    #[::core::prelude::v1::test]
    fn theme_json_parses_with_both_appearances() {
        let set: ThemeSet = serde_json::from_str(THEME_JSON).expect("parse theme.json");
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let config = set
                .themes
                .iter()
                .find(|config| config.mode == mode)
                .unwrap_or_else(|| panic!("missing {:?} theme", mode));
            let (accent, canvas, waiting, running, done) = if mode.is_dark() {
                ("#ffffff0f", "#141416", "#fa6e28", "#5b9aff", "#6fbf8f")
            } else {
                ("#0000000a", "#ffffff", "#fa5615", "#0060e2", "#2e7550")
            };
            assert_eq!(config.colors.sidebar_accent.as_deref(), Some(accent));
            assert_eq!(config.colors.background.as_deref(), Some(canvas));
            assert_eq!(config.colors.warning.as_deref(), Some(waiting));
            assert_eq!(config.colors.info.as_deref(), Some(running));
            assert_eq!(config.colors.success.as_deref(), Some(done));
            assert_eq!(config.colors.progress_bar.as_deref(), Some("#f2581b"));
            assert!(config.colors.sidebar_accent_foreground.is_some());
        }
    }
}
