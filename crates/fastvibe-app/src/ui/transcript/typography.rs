//! Transcript typography is applied to the native Markdown nodes so that search,
//! selection and streamed updates retain one document and its source offsets.
use super::*;
use gpui_kit::base::TextViewStyle;
use gpui_kit::base::text::{MarkdownBlockSpacing, MarkdownListLayout, MarkdownTableLayout};
use gpui_kit::component::Theme;

pub(super) fn code_features() -> FontFeatures {
    static FEATURES: std::sync::LazyLock<FontFeatures> = std::sync::LazyLock::new(|| {
        FontFeatures(Arc::new(vec![
            ("liga".into(), 0),
            ("clig".into(), 0),
            ("calt".into(), 0),
        ]))
    });
    FEATURES.clone()
}

fn heading(prose: Prose, level: u8, ink: Hsla, secondary: Hsla) -> StyleRefinement {
    let base = prose.font_size();
    let (size, leading) = match (prose, level) {
        (Prose::Side, 1..=4) => (14., 1.4),
        (_, 1) => (base * 4. / 3., 1.35),
        (_, 2) => (base * 1.1, 1.4),
        _ => (base, 1.5),
    };
    StyleRefinement::default()
        .text_size(px(size))
        .line_height(px(size * leading))
        .font_weight(if level == 1 {
            FontWeight::BOLD
        } else {
            FontWeight::SEMIBOLD
        })
        .text_color(if level >= 4 { secondary } else { ink })
}

fn block_spacing(prose: Prose) -> MarkdownBlockSpacing {
    let body = prose.font_size();
    let em = |n| px(body * n);
    let mut headings = [(em(1.2), em(0.4)); 6];
    // Heading margins use the heading's own em, including its size step.
    headings[0] = (em(1.2 * 4. / 3.), em(0.6 * 4. / 3.));
    headings[1] = (em(1.1 * 20. / 15.), em(1.1 * 8. / 16.5));
    if matches!(prose, Prose::Side) {
        headings[..4].fill((px(12.), px(4.)));
    }
    MarkdownBlockSpacing {
        paragraph_after: em(0.8),
        headings,
        list: (em(0.8), em(16. / 15.)),
        quote: (em(14. / 15.), em(14. / 15.)),
        rule: (em(20. / 15.), em(14. / 15.)),
        other: (em(0.8), em(0.8)),
        // The first item's top margin still collapses with its list.
        paragraph_to_list: em(0.4),
    }
}

pub(super) fn markdown_style(prose: Prose, theme: &Theme) -> TextViewStyle {
    let base = prose.font_size();
    let (ink, secondary) = (theme.foreground, theme.muted_foreground);
    let mut table = StyleRefinement::default()
        .rounded(crate::ui::tokens::RADIUS_LG)
        .border_1()
        .border_color(theme.sidebar_border)
        .text_size(px(base - 1.5))
        .line_height(px(base + 3.))
        .font_features(tabular_numbers());
    table.overflow.x = Some(Overflow::Scroll);
    let cells = StyleRefinement::default().px(px(12.)).py(px(8.));
    let code_ink =
        theme.foreground.blend(
            theme
                .warning
                .opacity(if theme.is_dark() { 0.52 } else { 0.63 }),
        );
    let code_ground = theme
        .warning
        .opacity(if theme.is_dark() { 0.14 } else { 0.10 });
    let body_ink = match prose {
        Prose::Document(_) => theme.background.blend(ink.opacity(0.84)),
        Prose::Thought(_) => theme.muted_foreground,
        _ => ink,
    };
    TextViewStyle::default()
        .with_foreground(body_ink)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_border(theme.border)
        .with_selection(theme.selection)
        .with_dark(theme.is_dark())
        .with_paragraph_gap(rems(px(base * 0.8) / theme.font_size))
        .with_block_spacing(block_spacing(prose))
        .with_heading(move |level| heading(prose, level, ink, secondary))
        .with_code_background(theme.muted)
        .with_code_block(
            StyleRefinement::default()
                .rounded(crate::ui::tokens::RADIUS_LG)
                .font_family(theme.mono_font_family.clone())
                .font_features(code_features())
                .text_size(px(12.))
                .line_height(px(20.)),
        )
        .with_table(table)
        .with_table_layout(MarkdownTableLayout {
            prose_column_min: px((base - 1.5) * 16.),
            edge_fade: px(32.),
        })
        .with_table_cell(cells)
        .with_table_head(
            StyleRefinement::default()
                .border_color(theme.border)
                .text_size(px(base - 2.5))
                .line_height(px(base - 1.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground),
        )
        .with_table_row_hover(theme.table_hover)
        .with_inline_code(HighlightStyle {
            color: Some(code_ink),
            background_color: Some(code_ground),
            ..Default::default()
        })
        .with_inline_code_style(
            StyleRefinement::default()
                .font_family(theme.mono_font_family.clone())
                .font_features(code_features())
                .text_size(px(base * 13. / 15.))
                .px(px(base / 3.))
                .py(px(base / 15.))
                .rounded(px(4.))
                .bg(code_ground)
                .text_color(code_ink),
        )
        .with_list_style(
            StyleRefinement::default()
                .font_features(tabular_numbers())
                .text_color(theme.muted_foreground),
        )
        .with_list_layout(MarkdownListLayout {
            ordered_indent: px(base * 28. / 15.),
            number_gap: px(base * 10. / 15.),
            unordered_indent: px(base * 26. / 15.),
            nested_unordered_offset: px(base * -4. / 15.),
            item_gap: px(base * 0.4),
            line_height: px(base * 1.6),
            bullet_center_x: px(base * 8. / 15.),
            bullet_top: px(base * 10. / 15.),
            bullet_size: px(5.),
            bullet_color: theme.background.blend(theme.muted_foreground.opacity(0.7)),
            ring_width: px(1.2),
            task_size: px(16.),
            task_top: px(base * 4. / 15.),
            task_check_size: px(10.),
            task_checked_color: theme.info,
        })
        .with_blockquote_style(
            StyleRefinement::default()
                .border_l_2()
                .border_color(theme.border)
                .pl(px(14.))
                .py(px(2.))
                .text_color(theme.muted_foreground),
        )
}

#[cfg(test)]
mod tests {
    use super::{FontWeight, Prose, TextSize, Theme, code_features, markdown_style, px};
    use gpui_kit::base::text::MarkdownBlockKind::{Heading, List, Paragraph, Quote, Rule};

    #[test]
    fn assistant_replies_use_the_same_foreground_as_the_users_prompt() {
        let theme = Theme::default();
        for size in TextSize::ALL {
            for kind in [Prose::Reply(size), Prose::Prompt(size)] {
                assert_eq!(markdown_style(kind, &theme).foreground(), theme.foreground);
            }
            assert_eq!(
                markdown_style(Prose::Document(size), &theme).foreground(),
                theme.background.blend(theme.foreground.opacity(0.84))
            );
        }
    }

    #[test]
    fn thoughts_follow_the_reading_size_and_use_the_muted_ink() {
        let theme = Theme::default();
        for size in TextSize::ALL {
            let thought = Prose::Thought(size);
            let font = size.prose() * 0.88;
            assert_eq!(thought.font_size(), font);
            assert_eq!(thought.leading(), px(font * 1.55));
            assert_eq!(
                markdown_style(thought, &theme).foreground(),
                theme.muted_foreground
            );
        }
    }

    #[test]
    fn table_headers_have_their_own_font_size_and_line_height() {
        let theme = Theme::default();
        for size in TextSize::ALL {
            let base = size.prose();
            let style = markdown_style(Prose::Reply(size), &theme);
            assert_eq!(style.table().text.font_size, Some(px(base - 1.5).into()));
            assert_eq!(style.table().text.line_height, Some(px(base + 3.).into()));
            assert_eq!(
                style.table_head().text.font_size,
                Some(px(base - 2.5).into())
            );
            assert_eq!(
                style.table_head().text.line_height,
                Some(px(base - 1.).into())
            );
            assert_eq!(style.table_cell().text.font_size, None);
            assert_eq!(style.table_cell().text.line_height, None);
        }
    }

    #[test]
    fn reply_spacing_collapses_siblings_and_keeps_lists_with_their_lead_in() {
        let theme = Theme::default();
        for size in TextSize::ALL {
            let style = markdown_style(Prose::Reply(size), &theme);
            let spacing = style.block_spacing().unwrap();
            for (prev, next, units) in [
                (None, Heading(1), 0.),
                (None, List, 0.),
                (Some(Paragraph), Paragraph, 12.),
                (Some(Paragraph), List, 6.),
                (Some(List), Paragraph, 16.),
                (Some(Heading(1)), Heading(2), 22.),
                (Some(Heading(2)), Paragraph, 8.),
                (Some(Paragraph), Heading(3), 18.),
                (Some(Quote), Rule, 20.),
                (Some(Rule), Paragraph, 14.),
            ] {
                let actual = spacing.gap_before(prev, next);
                let expected = px(size.prose() * units / 15.);
                assert!(
                    (f32::from(actual - expected)).abs() < 0.001,
                    "{prev:?} to {next:?}"
                );
            }
            let list = style.list_layout().unwrap();
            let nested = px(size.prose() * 22. / 15.);
            assert!(f32::from(list.nested_indent(false, false) - nested).abs() < 0.001);
            assert_eq!(list.nested_indent(true, false), list.ordered_indent);
            assert_eq!(list.nested_indent(false, true), list.unordered_indent);
            assert_eq!(list.bullet_size, px(5.));
            assert_eq!(list.item_gap, spacing.paragraph_to_list);
        }
    }

    #[test]
    fn reply_typography_scales_headings_lists_and_code_with_the_reading_size() {
        let theme = Theme::default();
        for size in TextSize::ALL {
            let document = markdown_style(Prose::Reply(size), &theme);
            let base = size.prose();
            for level in 1..=6 {
                let heading = document.heading(level);
                let (em, leading) = match level {
                    1 => (base * 4. / 3., 1.35),
                    2 => (base * 1.1, 1.4),
                    _ => (base, 1.5),
                };
                assert_eq!(heading.text.font_size, Some(px(em).into()));
                assert_eq!(heading.text.line_height, Some(px(em * leading).into()));
                assert_eq!(
                    heading.text.font_weight,
                    Some(if level == 1 {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                );
                assert_eq!(
                    heading.text.color,
                    Some(if level >= 4 {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    })
                );
            }
            assert_eq!(
                document.list_style().text.font_features,
                Some(super::tabular_numbers())
            );
            assert_eq!(
                document.inline_code_style().text.font_size,
                Some(px(base * 13. / 15.).into())
            );
            assert_eq!(
                document.inline_code_style().text.font_features,
                Some(code_features())
            );
            assert_eq!(document.selection(), theme.selection);
            assert_eq!(document.link(), theme.link);
        }
    }
}
