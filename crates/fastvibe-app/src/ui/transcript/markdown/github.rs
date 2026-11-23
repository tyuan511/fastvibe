//! A short GitHub reference in prose keeps its label and becomes an ordinary Markdown link.
use fastvibe_app::presentation::prose_ast;
use markdown::mdast::Node;
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

pub(super) fn has_reference(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|b| b[0] == b'#' && b[1].is_ascii_digit())
}

pub(in crate::ui::transcript) fn link<'a>(source: &'a str, project: Option<&str>) -> Cow<'a, str> {
    if !has_reference(source) {
        return source.into();
    }
    let Some(root) = prose_ast(source) else {
        return source.into();
    };
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:([a-zA-Z0-9][a-zA-Z0-9-]{0,38})/([a-zA-Z0-9_.-]{1,100}))?#([0-9]{1,9})")
            .unwrap()
    });
    let mut nodes = vec![&root];
    let mut linked = String::new();
    let mut copied = 0;
    while let Some(node) = nodes.pop() {
        match node {
            Node::Text(text) => {
                let Some(pos) = &text.position else { continue };
                let start = pos.start.offset;
                let raw = &source[start..pos.end.offset];
                for captures in REFERENCE.captures_iter(raw) {
                    let matched = captures.get(0).unwrap();
                    let before = &source[..start + matched.start()];
                    let after = &source[start + matched.end()..];
                    if before
                        .ends_with(|c: char| c.is_ascii_alphanumeric() || "_/&#.-\\".contains(c))
                        || after
                            .starts_with(|c: char| c.is_ascii_alphanumeric() || "_-".contains(c))
                        || (before.ends_with('[')
                            && (after.starts_with("](") || after.starts_with("][")))
                    {
                        continue;
                    }
                    let number = captures[3].trim_start_matches('0');
                    if number.is_empty() {
                        continue;
                    }
                    let repository =
                        if let (Some(owner), Some(repo)) = (captures.get(1), captures.get(2)) {
                            let repo = repo.as_str();
                            if repo.starts_with('-') || matches!(repo, "." | "..") {
                                continue;
                            }
                            Cow::Owned(format!("https://github.com/{}/{repo}", owner.as_str()))
                        } else if let Some(project) = project {
                            Cow::Borrowed(project)
                        } else {
                            continue;
                        };
                    linked.push_str(&source[copied..start + matched.start()]);
                    linked.push('[');
                    linked.push_str(matched.as_str());
                    linked.push_str("](");
                    linked.push_str(&repository);
                    linked.push_str("/issues/");
                    linked.push_str(number);
                    linked.push(')');
                    copied = start + matched.end();
                }
            }
            // Captions, destinations and literal examples belong to their original nodes.
            Node::Link(_)
            | Node::LinkReference(_)
            | Node::Image(_)
            | Node::ImageReference(_)
            | Node::Definition(_)
            | Node::Code(_)
            | Node::InlineCode(_)
            | Node::Html(_)
            | Node::Math(_)
            | Node::InlineMath(_) => {}
            _ => {
                if let Some(children) = node.children() {
                    nodes.extend(children.iter().rev());
                }
            }
        }
    }
    if copied == 0 {
        return source.into();
    }
    linked.push_str(&source[copied..]);
    linked.into()
}

/// Reuse the parsed result on repaint, including when an unlinked example contains a number.
pub(in crate::ui::transcript) fn document_links(
    id: gpui_kit::SharedString,
    original: String,
    project: Option<gpui_kit::SharedString>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::SharedString {
    use gpui_kit::{ElementId, SharedString};
    if !has_reference(&original) {
        return original.into();
    }
    let cache = window.use_keyed_state((ElementId::from(id), "github-references"), cx, |_, _| {
        None::<(String, Option<SharedString>, SharedString)>
    });
    if let Some((before, repo, shown)) = cache.read(cx)
        && before == &original
        && *repo == project
    {
        return shown.clone();
    }
    let shown: SharedString = link(&original, project.as_deref()).into_owned().into();
    cache.update(cx, |state, _| {
        *state = Some((original, project, shown.clone()))
    });
    shown
}

#[cfg(test)]
mod tests {
    use super::link;
    use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
    use std::borrow::Cow;

    const PROJECT: &str = "https://github.com/example/app";

    #[test]
    fn project_and_qualified_references_keep_their_visible_labels_and_mark_links() {
        let original = "参考 **#007**，然后查看 team/lib.v2#24。";
        let linked = link(original, Some(PROJECT));
        let [BlockNode::Paragraph(p)] = &parse_markdown(&linked, Default::default()).unwrap()[..]
        else {
            panic!("expected a paragraph")
        };
        let text = p.children().iter().map(|n| n.text()).collect::<String>();
        assert_eq!(text, "参考 #007，然后查看 team/lib.v2#24。");
        let links: Vec<_> = p
            .children()
            .iter()
            .flat_map(|n| {
                n.mark_runs().iter().filter_map(move |(range, mark)| {
                    let href = &mark.link.as_ref()?.url;
                    Some((&n.text()[range.clone()], href.as_ref()))
                })
            })
            .collect();
        assert_eq!(
            links,
            [
                ("#007", "https://github.com/example/app/issues/7"),
                ("team/lib.v2#24", "https://github.com/team/lib.v2/issues/24")
            ]
        );
        assert_eq!(
            link("#12 vs. a/b#1", None),
            "#12 vs. [a/b#1](https://github.com/a/b/issues/1)"
        );
    }

    #[test]
    fn leaves_literal_regions_existing_destinations_and_invalid_names_untouched() {
        let examples = [
            "`org/repo#1` and $$x#2$$",
            "~~~text\na/b#3\n~~~\n\n    a/b#3",
            "[org/repo#4](https://example.org/#5) ![#6](pic.png)",
            "[#1][ref]\n\n[ref]: https://example.org/#7",
            "streaming [#12](https://example.org",
            "<https://github.com/org/repo#1> https://example.org/path#12",
            r"\#8 &#35; &#12; word#9 path/to/repo#2 ##2",
            "#0 #1234567890 #45suffix #45-suffix a/..#4 a/-x#4 /#3",
            "<div data-ref='#10'>\n#11\n</div>",
        ];
        for example in examples {
            let document = link(example, Some(PROJECT));
            assert_eq!(document, example);
            assert!(matches!(document, Cow::Borrowed(_)));
        }
    }
}
