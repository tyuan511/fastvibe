//! The quote's children remain native Markdown, including their selection and links.
use super::*;

pub(super) fn extend(mut extensions: MarkdownExtensions, size: TextSize) -> MarkdownExtensions {
    let em = size.prose();
    for (kind, label, icon) in [
        ("note", "说明", "icons/hugeicons/information-circle.svg"),
        ("tip", "提示", "icons/hugeicons/idea.svg"),
        ("important", "重要", "icons/hugeicons/alert-square.svg"),
        ("warning", "警告", "icons/hugeicons/alert.svg"),
        ("caution", "注意", "icons/hugeicons/alert-diamond.svg"),
    ] {
        extensions = extensions.block_surface(kind, move |_, cx| {
            let theme = cx.theme();
            let color = match kind {
                "tip" => theme.success,
                "important" => theme.magenta,
                "warning" => theme.warning,
                "caution" => theme.danger,
                _ => theme.info,
            };
            div()
                .border_l_2()
                .border_color(color)
                .pl(px(14.))
                .py(px(2.))
                .child(
                    div()
                        .id(SharedString::from(format!("alert-heading-{kind}")))
                        .role(accesskit::Role::Note)
                        .aria_label(label)
                        .flex()
                        .items_center()
                        .gap(px(em * 7. / 15.))
                        .mb(px(em * 0.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(em * 14. / 15.))
                        .line_height(px(em * 14. / 15. * 1.4))
                        .text_color(color)
                        .child(app_icon(icon).size(px(em * 16. / 15.)).flex_shrink_0())
                        .child(label),
                )
        });
    }
    extensions.with_nested_block_surfaces()
}

#[cfg(test)]
mod tests {
    use super::{MarkdownExtensions, TextSize, extend};
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
    use std::sync::Arc;

    #[test]
    fn only_a_marked_quote_becomes_a_note_and_its_body_remains_markdown() {
        let ext = Arc::new(extend(MarkdownExtensions::default(), TextSize::default()));
        for kind in ["NOTE", "TIP", "Important", "Warning", "CAUTION"] {
            let src = format!("> [!{kind}]\n> See **details**.\n>\n> - item");
            let display = super::super::source(&src, false, true);
            let parsed = parse_markdown(&display, ext.clone()).unwrap();
            let [BlockNode::Surface { name, children, .. }] = parsed.as_slice() else {
                panic!("lost {kind}")
            };
            assert_eq!(name.as_ref(), kind.to_ascii_lowercase());
            assert_eq!(children.len(), 2);
            let BlockNode::Paragraph(p) = &children[0] else {
                panic!("missing note body")
            };
            assert_eq!(
                p.children().iter().map(|n| n.text()).collect::<String>(),
                "See details."
            );
        }
        for src in [
            "`[!TIP]`",
            "> [!TIP] extra",
            "> [!OTHER]\n> text",
            "~~~\n> [!NOTE]\n~~~",
        ] {
            assert!(
                !parse_markdown(src, ext.clone())
                    .unwrap()
                    .iter()
                    .any(|block| matches!(block, BlockNode::Surface { .. }))
            );
        }
    }

    #[test]
    fn alerts_inside_quotes_and_lists_keep_the_body_source_range() {
        let ext = Arc::new(extend(MarkdownExtensions::default(), TextSize::default()));
        for source in [
            "> [!NOTE]\n> outer\n>\n> > [!TIP]\n> > 建议",
            "- item\n  > [!TIP]\n  > 建议",
        ] {
            // Both the soft-break parser and the displayed hard-break form
            // must map selection back to the nested paragraph.
            for input in [source.into(), super::super::source(source, false, true)] {
                let blocks = parse_markdown(&input, ext.clone()).unwrap();
                let children = match &blocks[0] {
                    BlockNode::Surface { children, .. } => children,
                    BlockNode::List { children, .. } => {
                        let BlockNode::ListItem { children, .. } = &children[0] else {
                            panic!("missing list item")
                        };
                        children
                    }
                    other => panic!("unexpected root {other:?}"),
                };
                let BlockNode::Surface { name, children, .. } = &children[1] else {
                    panic!("missing nested alert in {input}")
                };
                assert_eq!(name.as_ref(), "tip");
                let span = children[0].span().unwrap();
                assert_eq!(&input[span.start..span.end], "建议");
            }
        }
    }
}
