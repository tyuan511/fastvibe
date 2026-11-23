use fastvibe_app::presentation::prose_ast;
use markdown::mdast::Node;

/// Kettu renders soft breaks in prose as hard breaks. Only text leaves may
/// receive the Markdown hard-break syntax. The rest keeps its original bytes.
pub(super) fn preserve(source: String) -> String {
    if !source.contains(['\n', '\r']) {
        return source;
    }
    let Some(root) = prose_ast(&source) else {
        return source;
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut nodes = vec![&root];
    while let Some(node) = nodes.pop() {
        if let Node::Text(text) = node {
            if !text.value.contains(['\r', '\n']) {
                continue;
            }
            let Some(span) = text.position.as_ref() else {
                continue;
            };
            let raw = &source[span.start.offset..span.end.offset];
            for (index, ch) in raw.match_indices(['\r', '\n']) {
                if ch == "\n" && raw[..index].ends_with('\r') {
                    continue;
                }
                let at = span.start.offset + index;
                out.push_str(&source[copied..at]);
                out.push_str("  ");
                copied = at;
            }
        } else if let Some(children) = node.children() {
            nodes.extend(children.iter().rev());
        }
    }
    if out.is_empty() {
        source
    } else {
        out.push_str(&source[copied..]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::text::{
        MarkdownExtensions,
        editor_host::{BlockNode, parse_markdown},
    };
    use std::sync::Arc;

    #[test]
    fn native_paragraph_keeps_the_lines_of_a_reply() {
        for newline in ["\n", "\r\n", "\r"] {
            let source = ["准备完毕", "**下一步**", "Done"].join(newline);
            let display = preserve(source);
            let blocks = parse_markdown(&display, Arc::new(MarkdownExtensions::default())).unwrap();
            let [BlockNode::Paragraph(p)] = blocks.as_slice() else {
                panic!("{display:?}")
            };
            let text = p
                .children()
                .iter()
                .map(|leaf| leaf.text())
                .collect::<String>();
            assert_eq!(text, "准备完毕\n下一步\nDone");
        }
    }

    #[test]
    fn only_prose_breaks_change_and_reapplication_is_stable() {
        let sections = [
            ("> line\n> next", "> line  \n> next"),
            ("- first\n  next", "- first  \n  next"),
            (
                "[a\nb](https://example.org)",
                "[a  \nb](https://example.org)",
            ),
            ("one\n\ntwo", "one\n\ntwo"),
            ("one  \ntwo", "one  \ntwo"),
            ("one\\\ntwo", "one\\\ntwo"),
            ("~~~sh\necho a\necho b\n~~~", "~~~sh\necho a\necho b\n~~~"),
            ("`code\nspan`", "`code\nspan`"),
            ("$$\na + b\n$$", "$$\na + b\n$$"),
            ("text $$a\nb$$ end", "text $$a\nb$$ end"),
            ("<!-- a\nb -->", "<!-- a\nb -->"),
            ("| x |\n|---|\n| 2 |", "| x |\n|---|\n| 2 |"),
        ];
        for (source, expected) in sections {
            let display = preserve(source.to_owned());
            assert_eq!(display, expected, "{source:?}");
            assert_eq!(preserve(display), expected);
        }
    }
}
