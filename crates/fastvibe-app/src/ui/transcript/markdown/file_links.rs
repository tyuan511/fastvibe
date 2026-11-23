use super::*;
use fastvibe_app::presentation::{file_refs::FileRef, pictures::MarkdownPictures};
use fastvibe_core::worktree::mentions::ProjectPaths;
use gpui_kit::base::text::{
    MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast::Node,
};
use gpui_kit::component::FocusableExt;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(in crate::ui::transcript) fn may_name_files(text: &str) -> bool {
    text.contains(['[', '`']) || text.contains(":codex-") || text.contains("<file:")
}

// Resolve reference-style links with their definitions before GPUI parses individual
// blocks. Only the outer link is actionable when its caption also contains inline code.
fn references(
    source: &str,
    root: &Path,
    files: &ProjectPaths,
    pictures: &MarkdownPictures,
) -> BTreeMap<usize, FileRef> {
    let mut refs = BTreeMap::new();
    let Some(document) = fastvibe_app::presentation::prose_ast(source) else {
        return refs;
    };
    let mut definitions = BTreeMap::new();
    let mut deferred = Vec::new();
    let mut nodes = vec![&document];
    let mut resolve = |offset, value: &str, inline| {
        if (inline || pictures.linked(value).is_none())
            && let Some(file) = FileRef::known(value, root, files, inline)
        {
            refs.insert(offset, file);
        }
    };
    while let Some(node) = nodes.pop() {
        let Some(pos) = node.position() else { continue };
        let offset = pos.start.offset;
        match node {
            Node::InlineCode(code) => resolve(offset, &code.value, true),
            Node::Link(link) => resolve(offset, &link.url, false),
            Node::Definition(d) => {
                definitions.entry(&d.identifier).or_insert(d.url.as_str());
            }
            Node::LinkReference(link) => deferred.push((offset, &link.identifier)),
            Node::Image(_) | Node::ImageReference(_) => {}
            _ => {
                if let Some(children) = node.children() {
                    nodes.extend(children.iter().rev());
                }
            }
        }
    }
    for (offset, id) in deferred {
        if let Some(value) = definitions.get(id) {
            resolve(offset, value, false);
        }
    }
    refs
}

const NAME: &str = "reply-file-link";

fn file_node(
    refs: &BTreeMap<usize, FileRef>,
    node: &Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    if !matches!(
        node,
        Node::InlineCode(_) | Node::Link(_) | Node::LinkReference(_)
    ) {
        return None;
    }
    let at = cx.offset() + node.position()?.start.offset;
    let file = refs.get(&at)?;
    let basename = Path::new(&file.path).file_name()?.to_str()?;
    Some(
        MarkdownNode::new(NAME, file.clone())
            .text(format!("{basename}{}", file.suffix()))
            .markdown(cx.node_source(node)?.to_owned()),
    )
}

struct FileLinks {
    refs: BTreeMap<usize, FileRef>,
    text_size: f32,
    root: PathBuf,
    run: Uuid,
    owner: WeakEntity<App>,
}
impl MarkdownPlugin for FileLinks {
    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        file_node(&self.refs, node, cx)
    }

    fn render(
        &self,
        node: &MarkdownNode,
        _: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> impl IntoElement {
        let Some(file) = node.data::<FileRef>() else {
            return div().child(node.as_text().to_owned()).into_any_element();
        };
        file_button(
            format!(
                "reply-file-{}-{}",
                self.run,
                node.source_range().map_or(0, |s| s.start)
            ),
            file,
            &self.root,
            self.run,
            self.owner.clone(),
            self.text_size,
            cx,
        )
        .into_any_element()
    }
}

pub(in crate::ui::transcript) fn file_button(
    key: String,
    file: &FileRef,
    root: &Path,
    run: Uuid,
    owner: WeakEntity<App>,
    text_size: f32,
    cx: &gpui_kit::App,
) -> Button {
    let basename = Path::new(&file.path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&file.path)
        .to_owned();
    let target = format!("{}{}", file.path, file.suffix());
    let suffix = file.suffix();
    let root = root.to_owned();
    let file = file.clone();
    Button::new(SharedString::from(key))
        .focus_ring(false)
        .ghost()
        .compact()
        .h_auto()
        .p_0()
        .min_w_0()
        .max_w_full()
        .rounded(tokens::RADIUS_SM)
        .text_color(cx.theme().foreground)
        .tooltip(target.clone())
        .accessibility_label(format!("打开文件 {target}"))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .text_size(px(text_size))
                .border_b_1()
                .border_color(cx.theme().border)
                .hover(|s| s.border_color(cx.theme().foreground))
                .pb(px(2.))
                .child(
                    app_icon(super::changes::file_icon(&file.path))
                        .size(tokens::ICON_MD)
                        .flex_shrink_0()
                        .mr(px(6.)),
                )
                .child(div().min_w_0().truncate().child(basename))
                .when(!suffix.is_empty(), |r| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_color(cx.theme().muted_foreground)
                            .child(suffix),
                    )
                }),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = owner.update(cx, |app, cx| {
                if app
                    .controller
                    .view
                    .as_ref()
                    .is_some_and(|v| v.runs.iter().any(|r| r.run_id == run))
                {
                    app.show_mentioned_file(&root, Path::new(&file.path), file.lines, cx);
                }
            });
        })
}
impl ReplyMedia {
    pub(in crate::ui::transcript) fn project_files(
        &self,
        text: &str,
        cx: &mut gpui_kit::App,
    ) -> prompt::Files {
        if !may_name_files(text) || !self.place.is_prose() {
            return Default::default();
        }
        prompt::Files::for_run(&self.owner, self.place.run, cx)
    }

    pub(in crate::ui::transcript) fn file_links(
        &self,
        extensions: MarkdownExtensions,
        source: &str,
        inventory: &prompt::Files,
        pictures: &MarkdownPictures,
        size: TextSize,
    ) -> MarkdownExtensions {
        let (Some(root), Some(files)) = (&inventory.root, &inventory.paths) else {
            return extensions;
        };
        let refs = references(source, root, files, pictures);
        if refs.is_empty() {
            return extensions;
        }
        let mut revision = DefaultHasher::new();
        refs.hash(&mut revision);
        extensions
            .parser_revision(revision.finish())
            .plugin(FileLinks {
                refs,
                text_size: size.prose(),
                root: root.clone(),
                run: self.place.run,
                owner: self.owner.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FileRef, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPictures,
        MarkdownPlugin, NAME, Node, Path, ProjectPaths, file_node, references,
    };
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
    use std::{collections::BTreeMap, sync::Arc};
    #[test]
    fn only_actual_file_mentions_in_prose_get_buttons_and_image_links_keep_the_gallery() {
        let cwd = Path::new("/repo");
        let files = ProjectPaths {
            files: vec!["Makefile".into(), "a.png".into(), "src/main.rs".into()],
            folders: vec!["src/".into()],
        };
        let text = "[build][m] and `src/main.rs:12`, [`Makefile`](https://example.org)\n\n\
            [picture](a.png) [external](/else/main.rs)\n\n\
            > :codex-file-citation{path=src/main.rs line_range_start=2 line_range_end=5}\n\n\
            ~~~md\n[example](src/main.rs)\n~~~\n\n[m]: Makefile#L42";
        let source = fastvibe_app::presentation::reply_markdown(text);
        let pictures = MarkdownPictures::collect(&source);
        assert!(pictures.linked("a.png").is_some());
        let found = references(&source, cwd, &files, &pictures);
        assert_eq!(
            found
                .into_iter()
                .map(|(offset, file)| {
                    (
                        source[offset..].chars().next().unwrap(),
                        file.path,
                        file.lines,
                    )
                })
                .collect::<Vec<_>>(),
            vec![
                ('[', "Makefile".into(), Some((42, 42))),
                ('`', "src/main.rs".into(), Some((12, 12))),
                ('[', "src/main.rs".into(), Some((2, 5)))
            ]
        );
    }

    #[test]
    fn native_paragraphs_resolve_forward_references_and_currency_without_claiming_examples() {
        struct Parser(BTreeMap<usize, FileRef>);
        impl MarkdownPlugin for Parser {
            fn name(&self) -> &str {
                NAME
            }
            fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
                file_node(&self.0, node, cx)
            }
        }
        let source = fastvibe_app::presentation::reply_markdown(
            "See [open][RECIPE] and $5 in `Makefile:3` or $10.\n\n\
             看 :codex-file-citation{path='src/条目[1].rs' line_range_start=8 line_range_end=9}。\n\n\
             [`Makefile`](https://example.org)\n\n~~~txt\n`Makefile`\n~~~\n\n[recipe]: Makefile#L42",
        );
        let paths = ProjectPaths {
            files: vec!["Makefile".into(), "src/条目[1].rs".into()],
            folders: vec!["src/".into()],
        };
        let refs = references(
            &source,
            Path::new("/repo"),
            &paths,
            &MarkdownPictures::collect(&source),
        );
        let registry = Arc::new(MarkdownExtensions::default().plugin(Parser(refs)));
        let blocks = parse_markdown(&source, registry).unwrap();
        let mut found = vec![];
        for block in &blocks {
            if let BlockNode::Paragraph(p) = block {
                for item in p.children().iter().filter_map(|n| n.as_custom()) {
                    let file = item.data::<FileRef>().unwrap();
                    found.push((item.as_text(), file.path.as_str(), file.lines));
                }
            }
        }
        assert_eq!(
            found,
            [
                ("Makefile:42", "Makefile", Some((42, 42))),
                ("Makefile:3", "Makefile", Some((3, 3))),
                ("条目[1].rs:8-9", "src/条目[1].rs", Some((8, 9))),
            ]
        );
    }
}
