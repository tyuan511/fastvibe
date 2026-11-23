//! Pictures carried by a message or tool and local image files explicitly named by a tool.
use super::*;
use anyhow::{Context, ensure};
use base64::Engine;
use fastvibe_core::harness::ToolStatus;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
mod markdown;
pub(super) use markdown::spaced_images;
pub use markdown::{MarkdownPictures, NamedPreview, PreviewLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackKind {
    Audio,
    Video,
}

impl PlaybackKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" | "webm" | "mkv" => Some(Self::Video),
            "mp3" | "aac" | "wav" | "m4a" | "aif" | "aiff" | "flac" | "ogg" | "oga" | "opus"
            | "weba" => Some(Self::Audio),
            _ => None,
        }
    }
}

pub fn image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "tif" | "tiff" | "bmp" | "ico" | "svg"
            )
        })
}

fn network_path(path: &str) -> bool {
    path.as_bytes()
        .get(..2)
        .is_some_and(|prefix| prefix.iter().all(|c| matches!(c, b'/' | b'\\')))
}

/// A tool may write a native filename or a file URI. Only local resources can be previewed.
pub fn local_file(value: &str) -> Option<PathBuf> {
    if value.is_empty() || network_path(value) || value.contains(['\0', '\n', '\r']) {
        return None;
    }
    let path = if let Some((scheme, rest)) = value.split_once(':')
        && scheme.eq_ignore_ascii_case("file")
    {
        if rest.starts_with("////") || rest.contains('\\') {
            return None;
        }
        let url = url::Url::parse(value).ok()?;
        if url.host_str().is_some_and(|h| h != "localhost") || network_path(url.path()) {
            return None;
        }
        url.to_file_path().ok()?
    } else if value.contains("://") {
        return None;
    } else if let Some(tail) = value.strip_prefix("~/") {
        std::env::home_dir()?.join(tail.trim_start_matches('/'))
    } else {
        value.into()
    };
    (!network_path(&path.to_string_lossy())).then_some(path)
}

#[derive(Clone, Debug)]
pub enum PictureSource {
    File(PathBuf),
    Inline(Arc<str>),
}

/// Treat ./name and name as one file without resolving symlinks or parent directories.
fn file_key(path: &Path) -> &Path {
    path.strip_prefix(".").unwrap_or(path)
}

impl PartialEq for PictureSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => file_key(a) == file_key(b),
            (Self::Inline(a), Self::Inline(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        }
    }
}

impl PictureSource {
    pub const MAX_FILE_BYTES: u64 = 64 << 20;

    fn resolve_file(path: &Path, directory: Option<&Path>) -> Result<PathBuf> {
        if path.is_absolute() {
            Ok(path.to_owned())
        } else {
            Ok(directory.context("无法确定这次操作的工作目录")?.join(path))
        }
    }

    /// A gallery checks metadata on a worker without decoding all the files it lists.
    pub fn available(&self, directory: Option<&Path>) -> bool {
        match self {
            Self::Inline(_) => true,
            Self::File(path) => Self::resolve_file(path, directory)
                .ok()
                .and_then(|p| p.metadata().ok())
                .is_some_and(|meta| meta.is_file() && meta.len() <= Self::MAX_FILE_BYTES),
        }
    }

    pub fn bytes(&self, directory: Option<&Path>) -> Result<Vec<u8>> {
        match self {
            Self::Inline(data) => {
                ensure!(data.len() <= 24 * 1024 * 1024, "图片数据过大");
                Ok(base64::engine::general_purpose::STANDARD
                    .decode(data.as_bytes())
                    .context("图片数据无法解码")?)
            }
            Self::File(path) => {
                let full = Self::resolve_file(path, directory)?;
                let mut options = fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(nix::libc::O_NONBLOCK);
                }
                let file = options.open(&full).context("无法打开图片文件")?;
                let meta = file.metadata()?;
                ensure!(meta.is_file(), "路径不是普通图片文件");
                ensure!(meta.len() <= Self::MAX_FILE_BYTES, "图片文件过大");
                let mut bytes = Vec::new();
                file.take(Self::MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() as u64 <= Self::MAX_FILE_BYTES, "图片文件过大");
                Ok(bytes)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub name: String,
    pub source: PictureSource,
}

impl Picture {
    /// A Markdown destination is a URL spelling of a filename, unlike a tool's native path.
    fn markdown_source(destination: &str) -> Option<PictureSource> {
        if let Some(data) = Self::inline_data(destination) {
            return Some(PictureSource::Inline(data.into()));
        }
        Self::markdown_file(destination).map(PictureSource::File)
    }

    pub(super) fn is_markdown_image(destination: &str) -> bool {
        Self::inline_data(destination).is_some() || Self::markdown_file(destination).is_some()
    }

    fn inline_data(destination: &str) -> Option<&str> {
        let (mime, data) = destination.strip_prefix("data:")?.split_once(";base64,")?;
        (mime.starts_with("image/") && !data.is_empty() && data.len() <= 24 << 20).then_some(data)
    }

    fn markdown_file(destination: &str) -> Option<PathBuf> {
        Self::local_destination(destination).filter(|path| image_file(path))
    }

    fn local_destination(destination: &str) -> Option<PathBuf> {
        if destination.is_empty() || destination.starts_with('#') {
            return None;
        }
        let file_uri = destination
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("file:"));
        if !file_uri
            && let Some((prefix, _)) = destination.split_once(':')
            && prefix.starts_with(|c: char| c.is_ascii_alphabetic())
            && prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
            && !(prefix.len() == 1 && destination[2..].starts_with(['/', '\\']))
        {
            return None;
        }
        let decoded;
        let name = if file_uri {
            destination
        } else {
            decoded = percent_encoding::percent_decode_str(destination)
                .decode_utf8()
                .ok()?;
            decoded.as_ref()
        };
        local_file(name)
    }

    pub fn resource(resource: &Resource) -> Option<Self> {
        let source = match &resource.source {
            ResourceSource::Path(path) => PictureSource::File(local_file(path)?),
            ResourceSource::Inline { data, .. } => PictureSource::Inline(data.clone()),
            ResourceSource::Url(url)
                if url
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case("file:")) =>
            {
                PictureSource::File(local_file(url)?)
            }
            // Older journals kept data URLs in the URL field.
            ResourceSource::Url(url) => {
                let (mime, data) = ResourceSource::data_uri(url)?;
                if !mime.starts_with("image/") {
                    return None;
                }
                PictureSource::Inline(data.into())
            }
            _ => return None,
        };
        let name = resource.name.clone().unwrap_or_else(|| match &source {
            PictureSource::File(path) => filename(path),
            PictureSource::Inline(_) => "图片".into(),
        });
        Some(Self { name, source })
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn block_picture(block: &ContentBlock) -> Option<Picture> {
    match block {
        ContentBlock::Image(r) => Picture::resource(r),
        ContentBlock::File(r)
            if r.media_type
                .as_deref()
                .is_some_and(|m| m.starts_with("image/"))
                || matches!(&r.source, ResourceSource::Inline { media_type, .. } if media_type.starts_with("image/")) =>
        {
            Picture::resource(r)
        }
        _ => None,
    }
}

/// The path through nested content blocks identifies a carried picture even when its bytes repeat.
pub fn carried_positions(blocks: &[ContentBlock]) -> Vec<(Vec<usize>, Picture)> {
    fn visit(blocks: &[ContentBlock], path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, Picture)>) {
        for (i, b) in blocks.iter().enumerate() {
            path.push(i);
            if let Some(picture) = block_picture(b) {
                out.push((path.clone(), picture));
            } else if let ContentBlock::File(Resource {
                source: ResourceSource::Content(inner),
                ..
            }) = b
            {
                visit(inner, path, out);
            }
            path.pop();
        }
    }
    let mut out = vec![];
    visit(blocks, &mut vec![], &mut out);
    out
}

pub fn carried_pictures(blocks: &[ContentBlock]) -> Vec<Picture> {
    carried_positions(blocks)
        .into_iter()
        .map(|(_, p)| p)
        .collect()
}

pub type PositionedPicture = (Vec<usize>, Picture);

pub struct ToolPictures<T = Picture> {
    pub pictures: Vec<T>,
    pub named: bool,
    pub previews: Vec<NamedPreview>,
}
impl ToolPictures {
    pub fn collect(tool: &ToolView) -> Self {
        let located = Self::positions(tool);
        Self {
            named: located.named,
            previews: located.previews,
            pictures: located.pictures.into_iter().map(|(_, p)| p).collect(),
        }
    }

    pub fn positions(tool: &ToolView) -> ToolPictures<PositionedPicture> {
        let mut pictures = carried_positions(&tool.output);
        if !pictures.is_empty() || tool.status != ToolStatus::Completed {
            return ToolPictures {
                named: false,
                previews: vec![],
                pictures,
            };
        }
        let mut previews = Vec::new();
        let read = (effective_tool_kind(tool) == ToolKind::Read && tool.files.is_empty())
            .then(|| tool_output::read_path(tool))
            .flatten();
        let mut seen = BTreeSet::new();
        for path in tool
            .files
            .iter()
            .filter(|f| f.kind != FileChangeKind::Delete)
            .map(|f| f.path.as_str())
            .chain(read)
        {
            let Some(path) = local_file(path) else {
                continue;
            };
            if !seen.insert(file_key(&path).to_owned()) {
                continue;
            }
            if let Some(kind) = PlaybackKind::from_path(&path) {
                previews.push(NamedPreview::Playable(path, kind));
            } else if image_file(&path) {
                previews.push(NamedPreview::Picture(pictures.len()));
                pictures.push((
                    vec![pictures.len()],
                    Picture {
                        name: filename(&path),
                        source: PictureSource::File(path),
                    },
                ));
            }
        }
        ToolPictures {
            named: !pictures.is_empty(),
            previews,
            pictures,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resource(source: ResourceSource) -> Resource {
        Resource {
            source,
            name: None,
            media_type: None,
            inline_text: None,
        }
    }

    #[test]
    fn local_and_historical_resources_keep_their_source_without_fetching_urls() {
        let file = local_file("file:///tmp/my%20picture.png").unwrap();
        assert_eq!(file.file_name().unwrap(), "my picture.png");
        assert_eq!(
            local_file("~/photo.png").unwrap(),
            std::env::home_dir().unwrap().join("photo.png")
        );
        for s in [
            "//server/image.png",
            r"\\server\share\image.png",
            "file://server/photo.png",
            "https://example.org/photo.png",
            "file:////server/photo.png",
        ] {
            assert!(local_file(s).is_none(), "{s}");
        }
        let picture = |source| block_picture(&ContentBlock::Image(resource(source)));
        assert!(picture(ResourceSource::Url("https://example.org/photo.png".into())).is_none());
        assert!(picture(ResourceSource::Id("result".into())).is_none());
        assert_eq!(
            picture(ResourceSource::Url("data:image/png;base64,YQ==".into()))
                .unwrap()
                .source
                .bytes(None)
                .unwrap(),
            b"a"
        );
        let inner = ContentBlock::File(resource(ResourceSource::Inline {
            media_type: "image/png".into(),
            data: "YQ==".into(),
        }));
        let nested = ContentBlock::File(resource(ResourceSource::Content(vec![inner])));
        assert_eq!(carried_pictures(&[nested]).len(), 1);
        assert!(PictureSource::Inline("!".into()).bytes(None).is_err());
        assert!(
            PictureSource::File("relative.png".into())
                .bytes(None)
                .is_err()
        );
    }

    #[test]
    fn tool_pictures_use_carried_results_then_completed_reads_or_surviving_image_changes() {
        let mut tool = ToolView::new("t".into());
        tool.kind = ToolKind::Read;
        tool.input = Some(json!({"file_path":"relative.PNG"}));
        assert!(ToolPictures::collect(&tool).pictures.is_empty());
        tool.status = ToolStatus::Completed;
        assert!(ToolPictures::collect(&tool).named);
        let file = |path: &str, kind| FileChange {
            path: path.into(),
            kind,
            old_path: None,
            diff: None,
            before: None,
            after: None,
        };
        tool.files = vec![
            file("deleted.png", FileChangeKind::Delete),
            file("plain.txt", FileChangeKind::Add),
            file("clip.mp4", FileChangeKind::Add),
            file("./kept.webp", FileChangeKind::Add),
            file("kept.webp", FileChangeKind::Update),
            file("note.wav", FileChangeKind::Update),
            file("./clip.mp4", FileChangeKind::Update),
            file("removed.mp4", FileChangeKind::Delete),
        ];
        let named = ToolPictures::collect(&tool);
        assert_eq!(named.pictures.len(), 1);
        assert_eq!(named.pictures[0].name, "kept.webp");
        assert_eq!(
            named.previews,
            [
                NamedPreview::Playable("clip.mp4".into(), PlaybackKind::Video),
                NamedPreview::Picture(0),
                NamedPreview::Playable("note.wav".into(), PlaybackKind::Audio)
            ]
        );
        tool.output
            .push(ContentBlock::Image(resource(ResourceSource::Inline {
                data: "YQ==".into(),
                media_type: "image/png".into(),
            })));
        let carried = ToolPictures::collect(&tool);
        assert!(!carried.named);
        assert!(carried.previews.is_empty());
        assert_eq!(carried.pictures.len(), 1);
        assert!(matches!(
            carried.pictures[0].source,
            PictureSource::Inline(_)
        ));
    }
}
