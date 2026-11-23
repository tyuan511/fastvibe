//! File references belong to their paragraph, list item or table. The native TextView draws
//! the added rows as empty-text custom blocks, keeping the original Markdown in one document.
use super::*;
use std::ops::Range;

pub(super) struct Block {
    range: Range<usize>,
    item: bool,
    folder: Option<PathBuf>,
    pub claims: Vec<PathBuf>,
}

impl Block {
    pub fn new(range: Range<usize>, item: bool) -> Self {
        Self {
            range,
            item,
            folder: None,
            claims: Vec::new(),
        }
    }

    pub fn code(&mut self, value: &str) {
        let value = value.trim();
        let Some(path) = code_path(value) else { return };
        if value.len() > 1 && value.ends_with(['/', '\\']) {
            if !value
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
            {
                self.folder = Some(path);
            }
        } else if image_file(&path) || PlaybackKind::from_path(&path).is_some() {
            let bare = !value.contains(['/', '\\', ':']);
            self.claims.push(match &self.folder {
                Some(folder) if bare => folder.join(path),
                _ => path,
            });
        }
    }

    fn insertion(&self, text: &str) -> (usize, String) {
        let start = self.range.start;
        let line = &text[..start];
        let line_start = line.rfind('\n').map_or(0, |i| i + 1);
        let mut prefix = text[line_start..start]
            .chars()
            .map(|ch| if matches!(ch, '>' | '\t') { ch } else { ' ' })
            .collect::<String>();
        if self.item {
            let first = text[start..self.range.end].lines().next().unwrap_or("");
            let marker = first.bytes().take_while(u8::is_ascii_digit).count() + 1;
            let padding = first
                .get(marker..)
                .unwrap_or("")
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect::<String>();
            prefix.push_str(&" ".repeat(marker));
            if (1..=4).contains(&padding.len()) {
                prefix.push_str(&padding);
            } else {
                prefix.push(' ');
            }
        }
        // Item spans may include the blank lines separating them from the next list or paragraph.
        let block = &text[self.range.clone()];
        let content_end = block.trim_end_matches([' ', '\t', '\n', '\r']).len();
        let at = block[content_end..]
            .find('\n')
            .map_or(self.range.end, |i| start + content_end + i + 1);
        (at, prefix)
    }
}

fn code_path(value: &str) -> Option<PathBuf> {
    if value.is_empty() || value.starts_with('#') || value.contains(['\r', '\n']) {
        return None;
    }
    let drive = value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && value
            .as_bytes()
            .get(1..3)
            .is_some_and(|s| s == b":/" || s == b":\\");
    let uri = value
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    if !drive
        && !uri
        && let Some((scheme, _)) = value.split_once(':')
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    {
        return None;
    }
    if value.contains(char::is_whitespace)
        && !(drive
            || uri
            || value.starts_with('/')
            || ["~/", "./", "../", "~\\", ".\\", "..\\"]
                .iter()
                .any(|p| value.starts_with(p)))
    {
        return None;
    }
    local_file(value)
}

#[derive(Default)]
pub struct PreviewLayout {
    /// Rendered ranges of inserted rows and their corresponding original insertion points.
    inserts: Vec<(Range<usize>, usize)>,
    rows: BTreeMap<usize, Vec<NamedPreview>>,
}

impl PreviewLayout {
    pub const MARKER: &'static str = "<!--fastvibe-picture-row-->";

    pub fn row(&self, offset: usize) -> Option<&[NamedPreview]> {
        self.rows.get(&offset).map(Vec::as_slice)
    }

    pub fn original_offset(&self, offset: usize) -> usize {
        let i = self
            .inserts
            .partition_point(|(rendered, _)| rendered.start <= offset);
        match self.inserts[..i].last() {
            Some((rendered, original)) => original + offset.saturating_sub(rendered.end),
            None => offset,
        }
    }

    /// At a shared boundary, a selection begins after the decorations and ends before them.
    pub fn rendered_range(&self, range: Range<usize>) -> Range<usize> {
        let translate = |offset, count: usize| match self.inserts[..count].last() {
            Some((rendered, original)) => rendered.end + (offset - original),
            None => offset,
        };
        let start = translate(
            range.start,
            self.inserts.partition_point(|(_, at)| *at <= range.start),
        );
        let end = translate(
            range.end,
            self.inserts.partition_point(|(_, at)| *at < range.end),
        );
        start..end.max(start)
    }
}

impl MarkdownPictures {
    /// Only ambiguous names (a bare filename or a single component at the filesystem root)
    /// disappear when absent. An explicit missing path still offers the normal retry action.
    pub fn ambiguous_paths(&self) -> impl Iterator<Item = &Path> {
        self.groups
            .iter()
            .flat_map(|(_, group)| group)
            .filter_map(|item| item.path(&self.pictures))
            .filter(|path| ambiguous(path))
    }

    pub fn preview_layout<'a>(
        &self,
        source: &'a str,
        show_ambiguous: impl Fn(&Path) -> bool,
    ) -> (Cow<'a, str>, PreviewLayout) {
        let mut placements = Vec::new();
        for (block, group) in &self.groups {
            let shown: Vec<_> = group
                .iter()
                .filter(|item| {
                    item.path(&self.pictures)
                        .is_none_or(|p| !ambiguous(p) || show_ambiguous(p))
                })
                .cloned()
                .collect();
            if !shown.is_empty() {
                let (at, prefix) = block.insertion(source);
                placements.push((at, prefix, shown));
            }
        }
        // Child groups close first when two list items end at the same byte.
        placements.sort_by_key(|(at, _, _)| *at);
        let mut layout = PreviewLayout::default();
        if placements.is_empty() {
            return (Cow::Borrowed(source), layout);
        }
        let mut out = String::with_capacity(source.len());
        let mut copied = 0;
        for (at, prefix, group) in placements {
            out.push_str(&source[copied..at]);
            let start = out.len();
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&prefix);
            layout.rows.insert(out.len(), group);
            out.push_str(PreviewLayout::MARKER);
            out.push('\n');
            layout.inserts.push((start..out.len(), at));
            copied = at;
        }
        out.push_str(&source[copied..]);
        (Cow::Owned(out), layout)
    }
}

fn ambiguous(path: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent.as_os_str().is_empty() || (parent.has_root() && parent.parent().is_none())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::markdown::{ParseOptions, mdast::Node, to_mdast};

    #[test]
    fn local_mentions_use_their_block_directory_and_yield_to_explicit_images() {
        let source = "# `title.png`\n\n目录 `./相册/`，`100%20.png`、`b.png`、[图](./other%20pic.jpg)、`b.png`。\n\n`./相册/b.png` 和 [上文](./相册/100%2520.png)，`./有 空格/c.svg`。\n\n![`alt.png`](./相册/b.png)";
        let doc = MarkdownPictures::collect(source);
        assert_eq!(
            doc.pictures
                .iter()
                .map(|p| p.source.clone())
                .collect::<Vec<_>>(),
            [
                "./相册/100%20.png",
                "./other pic.jpg",
                "./有 空格/c.svg",
                "./相册/b.png"
            ]
            .map(|p| PictureSource::File(p.into()))
        );
        let (rendered, layout) = doc.preview_layout(source, |_| true);
        assert_eq!(
            layout.rows.values().cloned().collect::<Vec<_>>(),
            [
                vec![NamedPreview::Picture(0), NamedPreview::Picture(1)],
                vec![NamedPreview::Picture(2)]
            ]
        );
        assert_eq!(doc.linked("./other%20pic.jpg"), Some(1));
        assert_eq!(
            doc.index_at(layout.original_offset(rendered.find("![").unwrap())),
            Some(3)
        );
    }

    #[test]
    fn shell_examples_code_blocks_and_remote_urls_stay_plain() {
        let source = "`convert a.png` `https://host/p.png` `//server/p.png` `file://server/p.png` `custom:icon.svg` [web](https://site/art.png)\n\n```sh\n`named.jpg`\n```\n\n    `indented.png`\n\n# `heading.png`";
        let doc = MarkdownPictures::collect(source);
        assert!(doc.pictures.is_empty());
        assert_eq!(doc.preview_layout(source, |_| true).0, source);
    }

    #[test]
    fn math_and_fenced_examples_do_not_add_files_to_the_gallery() {
        let source = "$$\n\\text{`fake.png`}\n$$\n\n`real.png` and $$\\text{[x](hidden.png)}$$\n\n```math\n`example.png`\n```";
        let doc = MarkdownPictures::collect(source);
        assert_eq!(
            doc.pictures
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["real.png"]
        );
        let (rendered, layout) = doc.preview_layout(source, |_| true);
        assert_eq!(layout.rows.len(), 1);
        assert!(rendered.contains("hidden.png)}$$\n<!--fastvibe-picture-row-->"));
        let prices = MarkdownPictures::collect("Between $5 and $10, see `cost.png`.");
        assert_eq!(prices.pictures[0].name, "cost.png");
    }

    #[test]
    fn only_ambiguous_mentions_wait_for_a_file_check_and_explicit_images_keep_their_place() {
        let source =
            "`maybe.png` `/logo.png` `./absent.png` `dir/missing.png`\n\n![explicit](other.png)";
        let doc = MarkdownPictures::collect(source);
        assert_eq!(
            doc.ambiguous_paths().collect::<Vec<_>>(),
            [Path::new("maybe.png"), Path::new("/logo.png")]
        );
        let (rendered, layout) = doc.preview_layout(source, |p| p == Path::new("maybe.png"));
        assert_eq!(
            layout.rows.values().next().unwrap(),
            &[0, 2, 3].map(NamedPreview::Picture)
        );
        assert_eq!(
            doc.index_at(layout.original_offset(rendered.find("![").unwrap())),
            Some(4)
        );
    }

    // Compare parsed Markdown trees including tight/loose list flags and all inline text.
    // Positions and the generated presentation-only rows are the only differences allowed.
    fn normalize(node: &mut Node, layout: &PreviewLayout, rows: &mut Vec<Vec<NamedPreview>>) {
        if let Some(children) = node.children_mut() {
            children.retain_mut(|child| {
                if let Node::Html(html) = child
                    && html.value == PreviewLayout::MARKER
                {
                    let at = html.position.as_ref().unwrap().start.offset;
                    rows.push(layout.row(at).expect("unmapped picture row").to_vec());
                    return false;
                }
                normalize(child, layout, rows);
                true
            });
        }
        node.position_set(None);
    }

    #[test]
    fn playable_mentions_keep_their_block_order_and_image_gallery_positions() {
        use NamedPreview::{Picture, Playable};
        let source = "`./录音/` `demo.WAV`、[视频](./clip%202.mp4)、`a.png`。\n\n`./录音/demo.WAV` [远程](https://host/clip.mp4) `ffmpeg -i other.mp4`\n\n![第二张](b.png)";
        let doc = MarkdownPictures::collect(source);
        let (_, layout) = doc.preview_layout(source, |_| true);
        assert_eq!(
            layout.rows.values().collect::<Vec<_>>(),
            [&vec![
                Playable("./录音/demo.WAV".into(), PlaybackKind::Audio),
                Playable("./clip 2.mp4".into(), PlaybackKind::Video),
                Picture(0),
            ]]
        );
        assert_eq!(doc.pictures.len(), 2);
        assert_eq!(doc.index_at(source.find("![").unwrap()), Some(1));
        assert_eq!(doc.linked("./clip%202.mp4"), None);
        let only = MarkdownPictures::collect("`maybe.mp3`");
        assert!(only.has_previews() && only.pictures.is_empty());
        assert!(
            only.preview_layout("`maybe.mp3`", |_| false)
                .1
                .rows
                .is_empty()
        );
    }

    #[test]
    fn rows_preserve_markdown_structure_and_selection_across_nested_blocks() {
        for (source, count) in [
            ("前文 `a.png`\n\n后文 `b.png`", 2),
            ("> - `a.png`\n>   - `b.png`\n> - 最后\n", 2),
            ("- > `a.png`\n  >\n  > `b.png`\n- 后文", 2),
            ("1. `a.png`\r\n\r\n2. 正文\r\n\r\n   `b.png`\r\n", 2),
            ("> > `a.png`\n> >\n> > 后文", 1),
            ("- `a.png`\n  - `b.png`", 2),
            ("- [x] `a.png`\n- [ ] 标题", 1),
            ("|图|名称|\n|---|---|\n|`a.png`|[B](b.gif)|\n\n尾", 1),
            ("> |图|\n> |---|\n> |`a.png`|\n>\n> 尾", 1),
            ("10.   > - `a.png`\n      >   - `b.png`\n11. 后文", 2),
            ("如图[^1]。\n\n[^1]: `foot.png`\n\n    更多说明。", 1),
            ("- `a.png`\n  > `b.png`\n  >\n  > 尾\n- 另一个", 2),
            ("来源 [图片][pic]\n\n[pic]: ./a.png\n", 1),
        ] {
            let doc = MarkdownPictures::collect(source);
            let (rendered, layout) = doc.preview_layout(source, |_| true);
            let parse = |s| to_mdast(s, &ParseOptions::gfm()).unwrap();
            let mut original = parse(source);
            let mut actual = parse(&rendered);
            let mut rows = vec![];
            normalize(&mut original, &PreviewLayout::default(), &mut vec![]);
            normalize(&mut actual, &layout, &mut rows);
            assert_eq!(actual, original, "{rendered}");
            assert_eq!(rows.len(), count, "{rendered}");
            // For all original character ranges, including both sides of an insertion, map
            // the reader's endpoints back to precisely the original UTF-8 offsets.
            let boundaries: Vec<_> = source
                .char_indices()
                .map(|(i, _)| i)
                .chain([source.len()])
                .collect();
            for (i, &start) in boundaries.iter().enumerate() {
                for &end in &boundaries[i..] {
                    let range = layout.rendered_range(start..end);
                    assert_eq!(
                        layout.original_offset(range.start)..layout.original_offset(range.end),
                        start..end
                    );
                    if let Some(c) = source.get(start..end).filter(|s| s.chars().count() == 1) {
                        assert_eq!(&rendered[range], c);
                    }
                }
            }
        }
    }
}
