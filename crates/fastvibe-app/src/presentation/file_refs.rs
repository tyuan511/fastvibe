//! File references in assistant prose. Resolution only consults the originating project's index.
use fastvibe_core::worktree::mentions::ProjectPaths;
use markdown::mdast::Node;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use std::{borrow::Cow, path::Path, sync::LazyLock};

const PREFIX: &str = ":codex-file-citation";
const DESTINATION: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'%')
    .add(b'#')
    .add(b'?')
    .add(b'(')
    .add(b')')
    .add(b'<')
    .add(b'>')
    .add(b'\\')
    .add(b'&')
    .add(b':');
static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r":codex-file-citation(?:\[[^\]\r\n]*\])?\{([^{}\r\n]*)\}").unwrap()
});
static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([\w-]+)=(?:"([^"]*)"|'([^']*)'|([^\s"'}]+))"#).unwrap());
static LINES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?::([0-9]+)(?::[0-9]+|[-–]([0-9]+))?|#L([0-9]+)(?:-L?([0-9]+))?)$").unwrap()
});

pub fn addressed_path(value: &str) -> (&str, Option<(usize, usize)>) {
    let Some(caps) = LINES.captures(value) else {
        return (value, None);
    };
    let number = |i| caps.get(i).and_then(|v| v.as_str().parse::<usize>().ok());
    let Some(start) = number(1).or_else(|| number(3)).filter(|&n| n > 0) else {
        return (value, None);
    };
    let end = number(2).or_else(|| number(4)).unwrap_or(start);
    if end < start {
        return (value, None);
    }
    (&value[..caps.get(0).unwrap().start()], Some((start, end)))
}

fn drive(path: &str) -> bool {
    matches!(path.as_bytes(), [first, b':', b'/' | b'\\', ..] if first.is_ascii_alphabetic())
}

fn has_scheme(path: &str) -> bool {
    path.split_once(':').is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileRef {
    pub path: String,
    pub lines: Option<(usize, usize)>,
}

impl FileRef {
    /// Fenced code, the labels of other links and unknown files never acquire file actions.
    pub fn known(
        value: &str,
        root: &Path,
        paths: &ProjectPaths,
        inline_code: bool,
    ) -> Option<Self> {
        let (target, lines) = addressed_path(value.trim());
        if target.is_empty() || target.starts_with(['#', '~']) || target.starts_with("//") {
            return None;
        }
        let url;
        let encoded = if target
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
        {
            url = url::Url::parse(target).ok()?;
            if url.host_str().is_some_and(|h| h != "localhost")
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            let path = url.path();
            path.strip_prefix('/').filter(|p| drive(p)).unwrap_or(path)
        } else {
            if has_scheme(target) && !drive(target) {
                return None;
            }
            target
        };
        let lookup = |value: &str| {
            let path = value.replace('\\', "/");
            let base = root.to_str()?.replace('\\', "/");
            if path.starts_with("//") || path.contains('\0') {
                return None;
            }
            let path = Path::new(&path);
            let path = if path.is_absolute() || drive(value) {
                path.strip_prefix(Path::new(&base)).ok()?
            } else {
                path
            };
            let relative = path
                .components()
                .filter(|c| *c != std::path::Component::CurDir)
                .map(|c| match c {
                    std::path::Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?
                .join("/");
            let i = paths.files.binary_search(&relative).ok()?;
            Some(Self {
                path: paths.files[i].clone(),
                lines,
            })
        };
        if inline_code && let Some(literal) = lookup(encoded) {
            return Some(literal);
        }
        lookup(&percent_decode_str(encoded).decode_utf8().ok()?)
    }

    pub fn suffix(&self) -> String {
        self.lines.map_or_else(String::new, |(a, b)| {
            if a == b {
                format!(":{a}")
            } else {
                format!(":{a}-{b}")
            }
        })
    }
}

#[derive(Clone, Copy)]
enum CitationFormat {
    Markdown,
    Label,
}

fn citation(attributes: &str, format: CitationFormat) -> Option<String> {
    let (mut path, mut start, mut end) = (None, None, None);
    for caps in ATTRIBUTE.captures_iter(attributes) {
        let value = (2..=4).find_map(|i| caps.get(i))?.as_str();
        match &caps[1] {
            "path" => path = Some(value.trim()),
            "line_range_start" => start = value.parse::<usize>().ok().filter(|&n| n > 0),
            "line_range_end" => end = value.parse::<usize>().ok(),
            _ => {}
        }
    }
    let path = path.filter(|p| !p.is_empty() && (!has_scheme(p) || drive(p)))?;
    let name = path
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path);
    let suffix = start.map_or_else(String::new, |n| {
        if let Some(last) = end.filter(|&last| last > n) {
            format!(":{n}-{last}")
        } else {
            format!(":{n}")
        }
    });
    if matches!(format, CitationFormat::Label) {
        return Some(format!("{name}{suffix}"));
    }
    let mut label = String::new();
    for ch in name.chars() {
        if r"\[]*_~`<>&".contains(ch) {
            label.push('\\');
        }
        label.push(ch);
    }
    Some(format!(
        "[{label}{suffix}]({}{suffix})",
        utf8_percent_encode(path, DESTINATION)
    ))
}

/// Convert a complete file directive only where Markdown treats it as ordinary prose.
/// Keep the wire text in storage. During streaming an unfinished attribute list has no visible text.
pub fn citations(text: &str, live: bool) -> Cow<'_, str> {
    format_citations(text, live, CitationFormat::Markdown)
}

/// Plain equivalents for the search index and compact previews without a Markdown renderer.
pub fn citation_labels(text: &str) -> Cow<'_, str> {
    format_citations(text, true, CitationFormat::Label)
}

fn format_citations(text: &str, live: bool, format: CitationFormat) -> Cow<'_, str> {
    if !text.contains(if live { ":codex-" } else { PREFIX }) {
        return Cow::Borrowed(text);
    }
    let Some(root) = super::prose_ast(text) else {
        return Cow::Borrowed(text);
    };
    let mut nodes = vec![&root];
    let mut result = String::new();
    let mut copied = 0;
    while let Some(node) = nodes.pop() {
        match node {
            Node::Text(t) => {
                let Some(pos) = &t.position else { continue };
                let original = &text[pos.start.offset..pos.end.offset];
                let escaped = |at| {
                    text[..pos.start.offset + at]
                        .bytes()
                        .rev()
                        .take_while(|&b| b == b'\\')
                        .count()
                        % 2
                        == 1
                };
                for caps in DIRECTIVE.captures_iter(original) {
                    let span = caps.get(0).unwrap().range();
                    if escaped(span.start) {
                        continue;
                    }
                    let Some(link) = citation(&caps[1], format) else {
                        continue;
                    };
                    result.push_str(&text[copied..pos.start.offset + span.start]);
                    result.push_str(&link);
                    copied = pos.start.offset + span.end;
                }
                if live
                    && pos.end.offset == text.len()
                    && let Some(at) = original.rfind(":codex-")
                    && pos.start.offset + at >= copied
                    && !escaped(at)
                {
                    let last = &original[at..];
                    if PREFIX.starts_with(last)
                        || last.strip_prefix(PREFIX).is_some_and(|tail| {
                            tail.starts_with(['{', '[']) && !tail.contains(['}', '\r', '\n'])
                        })
                    {
                        result.push_str(&text[copied..pos.start.offset + at]);
                        copied = text.len();
                    }
                }
            }
            Node::Link(_) | Node::LinkReference(_) | Node::Image(_) | Node::ImageReference(_) => {}
            _ => {
                if let Some(children) = node.children() {
                    nodes.extend(children.iter().rev());
                }
            }
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    result.push_str(&text[copied..]);
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn citations_are_markdown_links_in_prose_and_literal_in_examples() {
        let raw = r#":codex-file-citation[see]{path="src/译 文#1.rs" line_range_start=3 line_range_end='7'}"#;
        let text = format!(
            "**引用** {raw}\n\n`{raw}` [label {raw}](https://example.org)\n\n~~~txt\n{raw}\n~~~\n"
        );
        let dest = "%E8%AF%91%20%E6%96%87%231.rs";
        let expected = text.replacen(raw, &format!("[译 文#1.rs:3-7](src/{dest}:3-7)"), 1);
        assert_eq!(citations(&text, false), expected);
        assert_eq!(
            citations(
                "正文 :codex-file-citation{path=src/main.rs line_range_start=10}",
                false
            ),
            "正文 [main.rs:10](src/main.rs:10)"
        );
        for s in [
            "正文 :codex-file-citation{path=\"src/m",
            "正文 :codex-file-citation[lab",
        ] {
            assert_eq!(citations(s, true), "正文 ");
            assert_eq!(citations(s, false), s);
        }
        let bad = ":codex-file-citation{line_range_start=2}";
        assert_eq!(citations(bad, false), bad);
        for escaped in [
            r"\:codex-file-citation{path=example.rs}",
            r"\:codex-file-ci",
        ] {
            assert_eq!(citations(escaped, true), escaped);
        }
    }

    #[test]
    fn file_links_resolve_known_paths_and_stay_in_the_original_directory() {
        let files = ProjectPaths {
            files: vec!["Makefile".into(), "src/资料 #1.rs".into()],
            folders: vec![],
        };
        let root = Path::new("/project/a");
        for text in [
            "./src/%E8%B5%84%E6%96%99%20%231.rs:12:5",
            "file://localhost/project/a/src/资料%20%231.rs#L12",
            "/project/a/src/资料%20%231.rs:12",
        ] {
            let file = FileRef::known(text, root, &files, false).unwrap();
            assert_eq!(file.path, "src/资料 #1.rs");
            assert_eq!(file.lines, Some((12, 12)));
        }
        assert_eq!(
            FileRef::known("Makefile#L1-L9", root, &files, true)
                .unwrap()
                .lines,
            Some((1, 9))
        );
        assert_eq!(
            FileRef::known(
                r"C:\project\a\Makefile:4",
                Path::new(r"C:\project\a"),
                &files,
                false
            )
            .unwrap()
            .lines,
            Some((4, 4))
        );
        for s in [
            "https://example.com/Makefile",
            "file://remote/project/a/Makefile",
            "../Makefile",
            "/project/ab/Makefile",
            "//remote/Makefile",
            "%2e%2e/Makefile",
            "absent.rs",
            "custom:Makefile",
            "#L1",
        ] {
            assert!(FileRef::known(s, root, &files, false).is_none(), "{s}");
        }
    }
}
