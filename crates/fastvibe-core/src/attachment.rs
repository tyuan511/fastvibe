//! Durable input metadata. Binary payloads are loaded only when sent or previewed.
mod image;
pub use image::{ViewerImage, image_thumbnail, raster_preview, viewer_image, viewer_raster};

use crate::harness::model::{ContentBlock, Resource, ResourceSource};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

/// Save the original bytes without replacing an existing file if decoding or writing fails.
pub fn save_carried_bytes(path: &Path, base64: &str) -> Result<()> {
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    let engine = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let mut reader = base64::read::DecoderReader::new(base64.as_bytes(), &engine);
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    std::io::copy(&mut reader, &mut file)?;
    file.persist(path)?;
    Ok(())
}

pub const MAX_DRAFT_ATTACHMENTS: usize = 20;
pub const RESOURCE_PREFIX: &str = "fastvibe-attachment:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    File,
    Directory,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: Uuid,
    pub name: String,
    pub kind: AttachmentKind,
    pub path: Option<PathBuf>,
    /// Keeps a picked symlink or alternate spelling recognizable in a restored draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<PathBuf>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
}

impl Attachment {
    pub fn reference_path(&self) -> Option<&Path> {
        self.source_path.as_deref().or(self.path.as_deref())
    }

    /// Prefer the selected name inside the worktree, including a symlink the user picked.
    /// A picker can also spell the worktree itself differently (e.g. /var on macOS).
    pub fn relative_path(&self, root: &Path) -> Option<&Path> {
        [self.source_path.as_deref(), self.path.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|path| path.strip_prefix(root).ok())
            .find(|relative| {
                relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            })
    }

    pub fn resource_id(&self) -> String {
        format!("{RESOURCE_PREFIX}{}", self.id)
    }

    pub fn parse_resource_id(id: &str) -> Option<Uuid> {
        id.strip_prefix(RESOURCE_PREFIX)?.parse().ok()
    }

    pub(crate) fn block(&self) -> ContentBlock {
        let resource = Resource {
            source: ResourceSource::Id(self.resource_id()),
            name: Some(self.name.clone()),
            media_type: self.mime_type.clone(),
            inline_text: None,
        };
        if self.kind == AttachmentKind::Image {
            ContentBlock::Image(resource)
        } else {
            ContentBlock::File(resource)
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ImportedAttachment {
    pub attachment: Attachment,
    pub bytes: Option<Vec<u8>>,
}

impl std::fmt::Debug for ImportedAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportedAttachment")
            .field("attachment", &self.attachment)
            .field("byte_count", &self.bytes.as_ref().map(Vec::len))
            .finish()
    }
}

impl ImportedAttachment {
    pub fn from_path(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let canonical = path.canonicalize().context("附件路径不存在")?;
        let source_path = (path.is_absolute() && path != canonical).then(|| path.to_owned());
        let path = canonical;
        let metadata = path.metadata()?;
        ensure!(
            metadata.is_file() || metadata.is_dir(),
            "请选择普通文件或目录"
        );
        if metadata.is_file() {
            let mime = match path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "gif" => Some("image/gif"),
                "webp" => Some("image/webp"),
                _ => None,
            };
            if let Some(mime) = mime {
                let mut image = Self::image(name, mime, fs::read(&path).context("无法读取图片")?)?;
                image.attachment.path = Some(path);
                image.attachment.source_path = source_path;
                return Ok(image);
            }
        }
        Ok(Self {
            attachment: Attachment {
                id: Uuid::new_v4(),
                name,
                kind: if metadata.is_dir() {
                    AttachmentKind::Directory
                } else {
                    AttachmentKind::File
                },
                path: Some(path),
                source_path,
                mime_type: None,
                size: metadata.is_file().then_some(metadata.len()),
            },
            bytes: None,
        })
    }

    pub fn image(name: impl Into<String>, _mime_type: &str, bytes: Vec<u8>) -> Result<Self> {
        let (mime, bytes) = image::prepare_image(bytes)?;
        Ok(Self::embedded(
            name.into(),
            AttachmentKind::Image,
            mime,
            bytes,
        ))
    }
    pub fn text(name: impl Into<String>, text: String) -> Result<Self> {
        ensure!(!text.is_empty(), "粘贴内容为空");
        Ok(Self::embedded(
            name.into(),
            AttachmentKind::Text,
            "text/plain".into(),
            text.into_bytes(),
        ))
    }
    fn embedded(name: String, kind: AttachmentKind, mime: String, bytes: Vec<u8>) -> Self {
        Self {
            attachment: Attachment {
                id: Uuid::new_v4(),
                name,
                kind,
                path: None,
                source_path: None,
                mime_type: Some(mime),
                size: Some(bytes.len() as u64),
            },
            bytes: Some(bytes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carried_bytes_replace_the_destination_only_after_a_complete_decode() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("report.bin");
        super::save_carried_bytes(&path, "AQAB/w==")?;
        assert_eq!(fs::read(&path)?, [1, 0, 1, 255]);
        let broken = format!("{}!", "Zm9v".repeat(4096));
        assert!(super::save_carried_bytes(&path, &broken).is_err());
        assert_eq!(fs::read(&path)?, [1, 0, 1, 255]);
        super::save_carried_bytes(&path, "Zm8")?;
        assert_eq!(fs::read(&path)?, b"fo");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_picker_path_through_a_parent_resolves_against_its_actual_worktree() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let project = root.join("project");
        fs::create_dir(&project)?;
        fs::write(root.join("outside.txt"), "")?;
        fs::write(project.join("inside.txt"), "")?;
        let outside = ImportedAttachment::from_path(&project.join("../outside.txt"))?;
        assert_eq!(outside.attachment.relative_path(&project), None);
        let inside = ImportedAttachment::from_path(&project.join("../project/inside.txt"))?;
        assert_eq!(
            inside.attachment.relative_path(&project),
            Some(Path::new("inside.txt"))
        );
        Ok(())
    }
}
