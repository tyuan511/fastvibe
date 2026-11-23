//! Resolve CommonMark image destinations in the same document a transcript row displays.
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;

mod named;
use named::Block;
pub use named::PreviewLayout;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedPreview {
    Picture(usize),
    Playable(PathBuf, PlaybackKind),
}

impl NamedPreview {
    fn path<'a>(&'a self, pictures: &'a [Picture]) -> Option<&'a Path> {
        match self {
            Self::Picture(i) => match &pictures[*i].source {
                PictureSource::File(path) => Some(path),
                PictureSource::Inline(_) => None,
            },
            Self::Playable(path, _) => Some(path),
        }
    }
}

/// Offsets and links refer to the same files as the gallery, independent of the renderer.
#[derive(Default)]
pub struct MarkdownPictures {
    offsets: BTreeMap<usize, usize>,
    links: BTreeMap<String, usize>,
    groups: Vec<(Block, Vec<NamedPreview>)>,
    pub pictures: Arc<[Picture]>,
    pub viewer_items: Vec<NamedPreview>,
}

enum Occurrence {
    Image {
        offset: usize,
        source: PictureSource,
    },
    Under(Block),
    Link(PathBuf),
}

/// Collect the block owning each file and resolve reference links before assigning gallery
/// indices. An explicit image can take precedence over a mention earlier in the document.
struct Mentions {
    occurrences: Vec<Occurrence>,
    explicit: BTreeSet<PathBuf>,
    links: Vec<(String, PathBuf)>,
}

impl Mentions {
    fn parse(text: &str) -> Self {
        let mut occurrences = Vec::new();
        let mut explicit = BTreeSet::new();
        let mut blocks: Vec<Block> = Vec::new();
        let mut pending = Vec::new();
        let mut image_depth = 0;
        let mut in_heading = false;
        let mut in_footnote = false;
        let mut options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES;
        if text.contains("$$") {
            options.insert(Options::ENABLE_MATH);
        }
        for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
            if image_depth > 0 {
                // CommonMark parses formatting inside alt text; none of it is another preview.
                match event {
                    Event::Start(Tag::Image { .. }) => image_depth += 1,
                    Event::End(TagEnd::Image) => image_depth -= 1,
                    _ => {}
                }
                continue;
            }
            match event {
                // TextView flattens a footnote definition into one paragraph. Attach its
                // preview after the whole definition, including any indented continuations.
                Event::Start(Tag::FootnoteDefinition(_)) => {
                    in_footnote = true;
                    blocks.push(Block::new(range, false));
                }
                Event::Start(Tag::Paragraph | Tag::Table(_) | Tag::Item) if !in_footnote => {
                    let item = matches!(event, Event::Start(Tag::Item));
                    blocks.push(Block::new(range, item));
                }
                Event::End(end)
                    if end == TagEnd::FootnoteDefinition
                        || (!in_footnote
                            && matches!(end, TagEnd::Paragraph | TagEnd::Table | TagEnd::Item)) =>
                {
                    in_footnote = false;
                    if let Some(block) = blocks.pop()
                        && !block.claims.is_empty()
                    {
                        occurrences.push(Occurrence::Under(block));
                    }
                }
                Event::Start(Tag::Heading { .. }) => in_heading = true,
                Event::End(TagEnd::Heading(_)) => in_heading = false,
                Event::Start(Tag::Image { dest_url, .. }) => {
                    image_depth = 1;
                    if let Some(source) = Picture::markdown_source(&dest_url) {
                        if let PictureSource::File(path) = &source {
                            explicit.insert(file_key(path).to_owned());
                        }
                        occurrences.push(Occurrence::Image {
                            offset: range.start,
                            source,
                        });
                    }
                }
                Event::Start(Tag::Link { dest_url, .. }) => {
                    if let Some(path) = Picture::local_destination(&dest_url) {
                        let picture = image_file(&path);
                        if !picture && PlaybackKind::from_path(&path).is_none() {
                            continue;
                        }
                        if picture {
                            pending.push((dest_url.into_string(), file_key(&path).to_owned()));
                        }
                        if let Some(block) = blocks.last_mut().filter(|_| !in_heading) {
                            block.claims.push(path);
                        } else if picture {
                            occurrences.push(Occurrence::Link(path));
                        }
                    }
                }
                Event::Code(code) if !in_heading => {
                    if let Some(block) = blocks.last_mut() {
                        block.code(&code);
                    }
                }
                _ => {}
            }
        }
        Self {
            occurrences,
            explicit,
            links: pending,
        }
    }
}

#[derive(Default)]
struct Gallery {
    items: Vec<NamedPreview>,
    pictures: Vec<Picture>,
    files: BTreeMap<PathBuf, usize>,
}

impl Gallery {
    fn insert(&mut self, source: PictureSource) -> usize {
        let next = self.pictures.len();
        let name = match &source {
            PictureSource::File(path) => {
                let index = *self.files.entry(file_key(path).to_owned()).or_insert(next);
                if index != next {
                    return index;
                }
                filename(path)
            }
            PictureSource::Inline(_) => "图片".into(),
        };
        self.items.push(NamedPreview::Picture(next));
        self.pictures.push(Picture { name, source });
        next
    }
}

impl MarkdownPictures {
    pub fn may_contain(text: &str) -> bool {
        text.contains('[')
            || (text.contains('`') && text.contains('.'))
            || text.contains(":codex-file-citation")
    }

    pub fn collect(text: &str) -> Self {
        if !Self::may_contain(text) {
            return Self::default();
        }
        let mentions = Mentions::parse(text);
        let mut gallery = Gallery::default();
        let mut offsets = BTreeMap::new();
        let mut groups = Vec::new();
        let mut claimed = BTreeSet::new();
        for occurrence in mentions.occurrences {
            match occurrence {
                Occurrence::Image { offset, source } => {
                    offsets.insert(offset, gallery.insert(source));
                }
                Occurrence::Under(mut block) => {
                    let indices: Vec<_> = block
                        .claims
                        .drain(..)
                        .filter(|p| !mentions.explicit.contains(file_key(p)))
                        .filter(|p| claimed.insert(file_key(p).to_owned()))
                        .map(|p| match PlaybackKind::from_path(&p) {
                            Some(kind) => {
                                let item = NamedPreview::Playable(p, kind);
                                if kind == PlaybackKind::Video {
                                    gallery.items.push(item.clone());
                                }
                                item
                            }
                            None => NamedPreview::Picture(gallery.insert(PictureSource::File(p))),
                        })
                        .collect();
                    if !indices.is_empty() {
                        groups.push((block, indices));
                    }
                }
                Occurrence::Link(path) if !mentions.explicit.contains(file_key(&path)) => {
                    gallery.insert(PictureSource::File(path));
                }
                Occurrence::Link(_) => {}
            }
        }
        let links = mentions
            .links
            .into_iter()
            .map(|(url, file)| (url, gallery.files[&file]))
            .collect();
        Self {
            offsets,
            links,
            groups,
            pictures: gallery.pictures.into(),
            viewer_items: gallery.items,
        }
    }

    pub fn index_at(&self, offset: usize) -> Option<usize> {
        self.offsets.get(&offset).copied()
    }
    pub fn has_previews(&self) -> bool {
        !self.pictures.is_empty() || !self.groups.is_empty()
    }
    pub fn linked(&self, url: &str) -> Option<usize> {
        self.links.get(url).copied()
    }
}

/// Agents sometimes emit an unquoted absolute or ./ path containing spaces.
/// Wrap only those destinations; preserve code, already-valid images and literal examples.
pub(crate) fn spaced_images(text: &str) -> Cow<'_, str> {
    if !text.contains("![") || !text.contains(' ') {
        return Cow::Borrowed(text);
    }
    let mut protected = Parser::new(text)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => Some(range),
            _ => None,
        })
        .peekable();
    let mut output = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while let Some(start) = text[cursor..].find("![").map(|i| cursor + i) {
        cursor = start + 2;
        while protected.peek().is_some_and(|r| r.end <= start) {
            protected.next();
        }
        if let Some(r) = protected.peek()
            && r.start <= start
        {
            cursor = r.end;
            continue;
        }
        if text[..start]
            .bytes()
            .rev()
            .take_while(|b| *b == b'\\')
            .count()
            % 2
            == 1
        {
            continue;
        }
        let tail = &text[cursor..];
        let alt_end = tail.find([']', '[', '\n', '\r']);
        let Some(alt_end) = alt_end.filter(|i| tail[*i..].starts_with("](")) else {
            continue;
        };
        let from = cursor + alt_end + 2;
        let rest = &text[from..];
        let Some(end) = rest
            .find(['(', ')', '<', '>', '\n', '\r'])
            .filter(|i| rest[*i..].starts_with(')'))
        else {
            continue;
        };
        let path = &rest[..end];
        if !(path.starts_with(['/', '~'])
            || path.starts_with("./")
            || path.starts_with("../")
            || path
                .as_bytes()
                .get(1..3)
                .is_some_and(|s| s == b":/" || s == b":\\"))
        {
            continue;
        }
        if !path.contains(' ') || !Picture::is_markdown_image(path) {
            continue;
        }
        output.push_str(&text[copied..from]);
        output.push('<');
        output.push_str(&path.replace('\\', "\\\\"));
        output.push('>');
        copied = from + end;
        cursor = copied + 1;
    }
    if output.is_empty() {
        Cow::Borrowed(text)
    } else {
        output.push_str(&text[copied..]);
        Cow::Owned(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::{reply_markdown, safe_markdown};

    #[test]
    fn resolves_markdown_references_and_counts_each_local_file_once() {
        let text = "起点\n\n![前](./a%20b.png) ![后][shot]\n\n> ![重复](<a b.png>)\n\n[shot]: file:///tmp/test.webp";
        let prepared = reply_markdown(text);
        let pictures = MarkdownPictures::collect(&prepared);
        assert_eq!(prepared, text);
        assert_eq!(pictures.pictures.len(), 2);
        assert_eq!(pictures.index_at(prepared.find("![前]").unwrap()), Some(0));
        assert_eq!(pictures.index_at(prepared.find("![后]").unwrap()), Some(1));
        assert_eq!(
            pictures.index_at(prepared.find("![重复]").unwrap()),
            Some(0)
        );
        assert_eq!(pictures.pictures[0].name, "a b.png");
        assert_eq!(pictures.pictures[1].name, "test.webp");
        assert!(!safe_markdown(text).contains("![前]"));
    }

    #[test]
    fn file_links_open_the_same_picture_as_explicit_images() {
        let text = "[查看成品][shot]、[另存](./photo%20a.png)、[网页](https://example.com/a.png)、[文档](note.txt)\n\n[shot]: <photo a.png> \"最终图\"";
        let links = MarkdownPictures::collect(&reply_markdown(text));
        assert_eq!(links.pictures.len(), 1);
        assert_eq!(links.linked("photo a.png"), Some(0));
        assert_eq!(links.linked("./photo%20a.png"), Some(0));
        assert_eq!(links.linked("note.txt"), None);
        assert_eq!(links.linked("https://example.com/a.png"), None);

        let text = format!("{text}\n\n![原图][shot]");
        let mixed = MarkdownPictures::collect(&reply_markdown(&text));
        assert_eq!(mixed.pictures.len(), 1);
        assert_eq!(
            mixed.index_at(text.find("![原图]").unwrap()),
            mixed.linked("photo a.png")
        );
    }

    #[test]
    fn gallery_follows_display_order_even_when_links_precede_inline_pictures() {
        let text = "[最终图][final]\n\n- [附件](other.gif) 和 ![第一张](first.gif)\n- ![最终图](./final.gif)\n\n[final]: final.gif";
        let pictures = MarkdownPictures::collect(&reply_markdown(text));
        assert_eq!(
            pictures
                .pictures
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["first.gif", "other.gif", "final.gif"]
        );
        assert_eq!(pictures.linked("other.gif"), Some(1));
        assert_eq!(pictures.linked("final.gif"), Some(2));
        assert_eq!(pictures.index_at(text.find("![最终图]").unwrap()), Some(2));
    }

    #[test]
    fn repairs_spaces_in_real_images_and_leaves_code_examples_and_escaped_images_literal() {
        let literal = "    ![example](./code block.png)\n\n`![example](./code span.png)`\n\n~~~md\n![ex](./fenced ex.svg)\n~~~\n\n\\![example](./escaped name.png)";
        let text = format!("{literal}\n\n![输出](./设计 文件.png) 和 ![下一张](<./old name.gif>)");
        let repaired = reply_markdown(&text);
        assert_eq!(
            repaired,
            text.replace("](./设计 文件.png)", "](<./设计 文件.png>)")
        );
        let pictures = MarkdownPictures::collect(&repaired);
        assert_eq!(
            pictures
                .pictures
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["设计 文件.png", "old name.gif"]
        );
        assert!(
            MarkdownPictures::collect(&reply_markdown("尚在生成 ![输出](./unfinished.png"))
                .pictures
                .is_empty()
        );
    }

    #[test]
    fn only_local_images_and_encoded_pixels_are_loaded_by_a_message() {
        let source = "![a](https://example.com/photo.png) ![b](//server/file.png) ![c](file://server/a.png) ![d](vscode:demo.png) ![e](/etc/passwd)\n\n![p](data:image/png;base64,YQ==)\n\n<img src='https://example.com/x.png'>";
        let safe = reply_markdown(source);
        assert!(safe.contains("[图片](https://example.com/photo.png)"));
        assert!(!safe.contains("<img"));
        let pictures = MarkdownPictures::collect(&safe);
        assert_eq!(pictures.pictures.len(), 1);
        assert_eq!(pictures.pictures[0].source.bytes(None).unwrap(), b"a");
    }
}
