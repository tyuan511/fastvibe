//! Native image nodes share the document's Markdown source, selection and link definitions.
use super::*;
use crate::ui::transcript::media::PictureGrid;
use fastvibe_app::presentation::pictures::{MarkdownPictures, NamedPreview, PreviewLayout};
use gpui_kit::base::text::{
    MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast::Node,
};
use std::collections::BTreeSet;

#[derive(Clone)]
pub(in crate::ui::transcript) struct ReplyMedia {
    pub place: Place,
    pub session_for_commands: Option<Uuid>,
    pub owner: WeakEntity<App>,
}
#[derive(Clone)]
struct Images {
    context: ReplyMedia,
    document: Arc<MarkdownPictures>,
    layout: Arc<PreviewLayout>,
}

fn alt(node: &Node) -> Option<&str> {
    match node {
        Node::Image(image) => Some(&image.alt),
        Node::ImageReference(image) => Some(&image.alt),
        _ => None,
    }
}

struct ImageAt {
    // Relative to the block, so an incrementally parsed fragment also works after a prepend.
    offset: usize,
    alt: String,
}

fn image_paragraph(node: &Node) -> Option<Vec<ImageAt>> {
    let Node::Paragraph(p) = node else {
        return None;
    };
    let start = p.position.as_ref()?.start.offset;
    let mut items = vec![];
    for child in &p.children {
        if matches!(child, Node::Break(_))
            || matches!(child,Node::Text(t) if t.value.trim().is_empty())
        {
            continue;
        }
        items.push(ImageAt {
            offset: child.position()?.start.offset - start,
            alt: alt(child)?.into(),
        });
    }
    (!items.is_empty()).then_some(items)
}

impl Images {
    fn named(&self, start: usize, group: &[NamedPreview]) -> AnyElement {
        let mut column = div().w_full().min_w_0().flex().flex_col().gap(px(6.));
        let mut items = group.iter().enumerate().peekable();
        while let Some((index, item)) = items.next() {
            let key = format!("reply-named-{start}-{index}");
            match item {
                NamedPreview::Picture(i) => {
                    let mut pictures = vec![(*i, "")];
                    while let Some((_, NamedPreview::Picture(i))) =
                        items.next_if(|(_, next)| matches!(next, NamedPreview::Picture(_)))
                    {
                        pictures.push((*i, ""));
                    }
                    column = column.child(self.row(key, &pictures));
                }
                NamedPreview::Playable(path, kind) => {
                    column = column.child(media::named_player(
                        key,
                        path.clone(),
                        *kind,
                        self.context.place.clone(),
                        self.context.owner.clone(),
                    ));
                }
            }
        }
        column.into_any_element()
    }

    fn show(&self, start: usize, items: &[ImageAt]) -> AnyElement {
        let mut seen = BTreeSet::new();
        let selected: Vec<_> = items
            .iter()
            .filter_map(|item| {
                let index = self
                    .document
                    .index_at(self.layout.original_offset(start + item.offset))?;
                seen.insert(index).then_some((index, item.alt.as_str()))
            })
            .collect();
        if selected.is_empty() {
            return div()
                .child(
                    items
                        .iter()
                        .map(|item| item.alt.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
                .into_any_element();
        }
        self.row(format!("reply-image-{start}"), &selected)
    }

    fn row(&self, key: String, selected: &[(usize, &str)]) -> AnyElement {
        let pictures = self.document.pictures.clone();
        match selected {
            [] => div().into_any_element(),
            [(index, alt)] => PictureCard {
                key,
                picture: pictures[*index].clone(),
                place: self.context.place.markdown(*index, &pictures[*index]),
                owner: self.context.owner.clone(),
                alt: (!alt.is_empty()).then(|| alt.to_string()),
            }
            .into_any_element(),
            _ => PictureGrid {
                key,
                place: self.context.place.clone(),
                pictures,
                indices: selected.iter().map(|(i, _)| *i).collect(),
                owner: self.context.owner.clone(),
            }
            .into_any_element(),
        }
    }
}

impl MarkdownPlugin for Images {
    fn name(&self) -> &str {
        "reply-picture"
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let alt = alt(node)?;
        Some(
            MarkdownNode::new(self.name(), ())
                .text(if alt.is_empty() { "图片" } else { alt }.to_owned())
                .markdown(cx.node_source(node)?.to_owned()),
        )
    }
    fn render(
        &self,
        node: &MarkdownNode,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) -> impl IntoElement {
        self.show(
            node.source_range().map_or(0, |r| r.start),
            &[ImageAt {
                offset: 0,
                alt: node.as_text().to_owned(),
            }],
        )
    }
}

fn named_row(node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    matches!(node, Node::Html(html) if html.value == PreviewLayout::MARKER)
        .then(|| MarkdownNode::new("reply-named-pictures", ()))
}

impl ReplyMedia {
    pub(in crate::ui::transcript) fn extend(
        self,
        registry: MarkdownExtensions,
        pictures: Arc<MarkdownPictures>,
        layout: Arc<PreviewLayout>,
    ) -> MarkdownExtensions {
        let images = Images {
            context: self,
            document: pictures,
            layout,
        };
        let named = images.clone();
        registry
            .plugin(images.clone())
            .block_parser(named_row)
            .block_renderer("reply-named-pictures", move |node, _, _| {
                let start = node.source_range().map_or(0, |r| r.start);
                let group = named.layout.row(start).unwrap_or_default();
                named.named(start, group)
            })
            .block_parser(|node, cx| {
                let items = image_paragraph(node)?;
                let text = items
                    .iter()
                    .map(|i| i.alt.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(
                    MarkdownNode::new("reply-pictures", items)
                        .text(text)
                        .markdown(cx.node_source(node)?.to_owned()),
                )
            })
            .block_renderer("reply-pictures", move |node, _, _| {
                images.show(
                    node.source_range().map_or(0, |r| r.start),
                    node.data::<Vec<ImageAt>>()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkdownPictures, alt, image_paragraph};
    use fastvibe_app::presentation::reply_markdown;

    #[test]
    fn native_document_keeps_preview_rows_out_of_text_and_preserves_their_owners() {
        use super::{NamedPreview, PreviewLayout, named_row};
        use gpui_kit::base::text::{
            MarkdownExtensions,
            editor_host::{BlockNode, parse_markdown},
        };
        let source = reply_markdown(
            "原样 <!--fastvibe-picture-row-->\n\n- 外层 `a.png`\n  - 内层 `b.png`\n\n|结果|\n|---|\n|`c.png`|\n\n收尾 *强调*",
        );
        let doc = MarkdownPictures::collect(&source);
        let (rendered, layout) = doc.preview_layout(&source, |_| true);
        let registry = std::sync::Arc::new(MarkdownExtensions::default().block_parser(named_row));
        let blocks = parse_markdown(&rendered, registry.clone()).unwrap();
        let original = parse_markdown(&source, registry).unwrap();
        fn walk(
            nodes: &[BlockNode],
            depth: usize,
            layout: &PreviewLayout,
            parts: &mut Vec<String>,
            rows: &mut Vec<(usize, Vec<NamedPreview>)>,
        ) {
            for node in nodes {
                match node {
                    BlockNode::Custom { node, .. } => {
                        assert_eq!(node.name(), "reply-named-pictures");
                        assert!(node.as_text().is_empty());
                        let at = node.source_range().unwrap().start;
                        rows.push((depth, layout.row(at).unwrap().to_vec()));
                    }
                    BlockNode::ListItem { children, .. } => {
                        walk(children, depth + 1, layout, parts, rows)
                    }
                    BlockNode::List { children, .. } | BlockNode::Root { children, .. } => {
                        walk(children, depth, layout, parts, rows)
                    }
                    BlockNode::Paragraph(p) => {
                        parts.push(p.children().iter().map(|n| n.text()).collect())
                    }
                    BlockNode::Table(table) => parts.extend(
                        table
                            .rows()
                            .flatten()
                            .map(|p| p.children().iter().map(|n| n.text()).collect()),
                    ),
                    _ => panic!("unexpected node {node:?}"),
                }
            }
        }
        let (mut before, mut after, mut rows) = (vec![], vec![], vec![]);
        walk(
            &original,
            0,
            &PreviewLayout::default(),
            &mut before,
            &mut vec![],
        );
        walk(&blocks, 0, &layout, &mut after, &mut rows);
        assert_eq!(before, after);
        assert_eq!(
            after,
            [
                "原样 <!--fastvibe-picture-row-->",
                "外层 a.png",
                "内层 b.png",
                "结果",
                "c.png",
                "收尾 强调"
            ]
        );
        assert_eq!(
            rows,
            [(2, 0), (1, 1), (0, 2)].map(|(depth, i)| (depth, vec![NamedPreview::Picture(i)]))
        );
    }

    #[test]
    fn grid_nodes_and_inline_images_bind_to_the_rendered_utf8_source_offsets() {
        let text = "> ![一](./one.png)  \n> ![二][two]\n> ![三](three.png) ![四](four.png)\n\n前缀 ![alone][two] 后缀\n\n[two]: <./第二 张.png>";
        let source = reply_markdown(text);
        let pictures = MarkdownPictures::collect(&source);
        let root = ::markdown::to_mdast(&source, &::markdown::ParseOptions::gfm()).unwrap();
        let quote = &root.children().unwrap()[0];
        let paragraph = &quote.children().unwrap()[0];
        let start = paragraph.position().unwrap().start.offset;
        let items = image_paragraph(paragraph).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| pictures.index_at(start + i.offset))
                .collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2), Some(3)]
        );
        let mixed = &root.children().unwrap()[1];
        assert!(image_paragraph(mixed).is_none());
        let inline = &mixed.children().unwrap()[1];
        assert_eq!(alt(inline), Some("alone"));
        assert_eq!(
            pictures.index_at(inline.position().unwrap().start.offset),
            Some(1)
        );
    }
}
