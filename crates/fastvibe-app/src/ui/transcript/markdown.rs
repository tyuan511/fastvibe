use gpui_kit::component::FocusableExt;
mod alerts;
mod breaks;
mod fence;
use fence::commands::Origin;
mod file_links;
pub(super) mod github;
mod images;
pub(super) use file_links::{file_button, may_name_files};
pub(super) use images::ReplyMedia;
mod math;
pub(super) mod svg;
mod table;
pub(in crate::ui) fn source(text: &str, live: bool, pictures: bool) -> SharedString {
    let fenced = svg::fence_elements(text, live);
    let safe = if pictures {
        fastvibe_app::presentation::streaming_reply_markdown(&fenced, live)
    } else {
        safe_markdown(&fenced)
    };
    math::prepare(breaks::preserve(safe)).into()
}

pub(super) use self::table::table_footer;
use super::*;
use gpui_kit::base::{
    motion::Easing,
    text::{InlineElement, InlineRenderContext, MarkdownExtensions},
};
use std::sync::LazyLock;

pub(super) fn writing_caret(
    context: &InlineRenderContext,
    _: &mut Window,
    cx: &mut gpui_kit::App,
) -> InlineElement {
    let side = px(6.);
    let gap = px(4.);
    let baseline = side + context.font_size() * 0.1;
    let caret = div()
        .size(side)
        .rounded(px(1.5))
        .bg(cx.theme().progress_bar);
    let mark = if cx.reduce_motion() {
        caret.into_any_element()
    } else {
        caret
            .with_animation(
                "writing-caret",
                Animation::new(Duration::from_secs(1)).repeat(),
                |caret, t| {
                    let pulse = Easing::EaseInOut.sample(1. - (2. * t - 1.).abs());
                    caret.opacity(1. - 0.7 * pulse)
                },
            )
            .into_any_element()
    };
    InlineElement::new(div().w(gap + side).h(baseline).pl(gap).child(mark)).with_baseline(baseline)
}

pub(super) fn extensions(source: &SharedString, live: bool, prose: Prose) -> MarkdownExtensions {
    // Stable parser identities allow keyed Markdown views to reuse their AST between paints.
    static REGISTRIES: LazyLock<[[MarkdownExtensions; 2]; 3]> = LazyLock::new(|| {
        TextSize::ALL.map(|size| {
            [false, true].map(|live| {
                math::extend(alerts::extend(MarkdownExtensions::default(), size), live)
                    .block_parser(fence::parse)
                    .block_renderer(fence::NAME, move |node, w, cx| {
                        fence::render(node, size, live, fence::Placement::Document, w, cx)
                    })
            })
        })
    });
    static TOOL_RESULTS: LazyLock<[MarkdownExtensions; 2]> = LazyLock::new(|| {
        let size = Prose::ToolResult.size();
        [false, true].map(|live| {
            REGISTRIES[size as usize][usize::from(live)]
                .clone()
                .block_renderer(fence::NAME, move |node, w, cx| {
                    fence::render(node, size, live, fence::Placement::ToolSection, w, cx)
                })
        })
    });
    let size = prose.size();
    let registry = if matches!(prose, Prose::ToolResult) {
        &TOOL_RESULTS[usize::from(live)]
    } else {
        &REGISTRIES[size as usize][usize::from(live)]
    };
    math::numbered_blocks(registry.clone(), source, live, size)
}

pub(super) fn reply_commands(
    extensions: MarkdownExtensions,
    size: TextSize,
    live: bool,
    session: Uuid,
    run: Uuid,
    owner: WeakEntity<App>,
) -> MarkdownExtensions {
    let origin = Origin {
        session,
        run,
        owner,
    };
    extensions.block_renderer(fence::NAME, move |node, w, cx| {
        fence::render(node, size, live, fence::Placement::Reply(&origin), w, cx)
    })
}

fn action(id: SharedString, label: &'static str, size: f32) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .small()
        .size(px(size))
        .p_0()
        .rounded(crate::ui::tokens::RADIUS_SM)
        .accessibility_label(label)
        .tooltip(label)
}

pub(super) fn copy_action(
    key: &str,
    label: &'static str,
    text: SharedString,
    size: f32,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Button {
    let copied = window.use_keyed_state(SharedString::from(format!("{key}-copied")), cx, |_, _| {
        None::<std::time::Instant>
    });
    let recent = copied
        .read(cx)
        .is_some_and(|stamp| stamp.elapsed() < Duration::from_millis(1500));
    action(
        format!("{key}-copy").into(),
        if recent { "已复制" } else { label },
        size,
    )
    .child(
        app_icon(if recent {
            "icons/hugeicons/check.svg"
        } else {
            "icons/hugeicons/copy.svg"
        })
        .size(crate::ui::tokens::ICON_SM),
    )
    .on_click(move |_, window, cx| {
        cx.stop_propagation();
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        let stamp = std::time::Instant::now();
        copied.update(cx, |when, cx| {
            *when = Some(stamp);
            cx.notify();
        });
        let copied = copied.downgrade();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let _ = copied.update(cx, |when, cx| {
                    if *when == Some(stamp) {
                        *when = None;
                        cx.notify();
                    }
                });
            })
            .detach();
    })
}

#[cfg(test)]
mod writing_tests {
    use super::{MarkdownExtensions, writing_caret};
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};

    fn target(source: &str) -> Option<&str> {
        let plain = parse_markdown(source, Default::default()).unwrap();
        let styled = parse_markdown(
            source,
            MarkdownExtensions::default()
                .with_prose_suffix(writing_caret)
                .into(),
        )
        .unwrap();
        assert_eq!(
            plain, styled,
            "the writing indicator must not change parsed content or source spans"
        );
        let span = BlockNode::trailing_prose(&styled)?;
        Some(&source[span.start..span.end])
    }

    #[test]
    fn writing_marker_uses_the_last_visible_prose_even_with_formatting_and_definitions() {
        for (source, last) in [
            ("Hi!", "Hi!"),
            (
                "标题\n\n回复 **hello** 和 [文档](./readme)",
                "回复 **hello** 和 [文档](./readme)",
            ),
            ("Before\n\n### Title", "### Title"),
            ("First\n\n`末尾`\n\n[ref]: /tmp/ref", "`末尾`"),
            ("- one\n- two", "two"),
            ("1. one\n2. two", "two"),
            ("- one\n  - nested", "- one\n  - nested"),
            ("- one\n\n- two", "- two"),
            ("- one\r\n\r\n- two", "- two"),
            ("- one\n\n  continued\n- two", "- two"),
        ] {
            assert_eq!(target(source), Some(last), "{source}");
        }
    }

    #[test]
    fn a_final_table_fence_quote_or_rule_replaces_the_text_caret() {
        assert_eq!(target(""), None);
        for end in [
            "> text",
            "---",
            "```rust\nlet x = 1;\n```",
            "| a | b |\n|---|---|\n| 1 | 2 |",
        ] {
            let source = format!("Earlier\n\n{end}");
            assert_eq!(target(&source), None, "{source}");
        }
    }

    #[test]
    fn table_alignment_inference_keeps_source_offsets_for_search_and_copy() {
        let original = "> | 名称 | 数量 | 固定 |\n> | --- | --- | :--- |\n> | A | **1.5%** | 3 |";
        assert_eq!(super::source(original, false, false).as_ref(), original);
    }
}
