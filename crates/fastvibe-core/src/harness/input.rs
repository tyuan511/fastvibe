use super::AgentRequest;
use crate::attachment::AttachmentKind;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashSet;
use url::Url;

#[derive(Clone, Copy)]
pub(super) enum NativeInput {
    Codex,
    Claude,
}

impl NativeInput {
    pub(super) fn encode(self, request: &AgentRequest) -> Result<Value> {
        self.content(&request.prompt, &request.attachments)
    }
    pub(super) fn content(
        self,
        prompt: &str,
        attachments: &[crate::attachment::ImportedAttachment],
    ) -> Result<Value> {
        if matches!(self, Self::Claude) && attachments.is_empty() {
            return Ok(json!(prompt));
        }

        let mut blocks = Vec::new();
        if !prompt.trim().is_empty() {
            blocks.push(text(prompt));
        }
        let mut seen = HashSet::new();
        for imported in attachments {
            let attachment = &imported.attachment;
            if !seen.insert(attachment.id) {
                continue;
            }
            let block = match attachment.kind {
                AttachmentKind::Image => {
                    let mime = attachment
                        .mime_type
                        .as_deref()
                        .context("Missing image type")?;
                    ensure!(
                        matches!(
                            mime,
                            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                        ),
                        "Unsupported image type: {mime}"
                    );
                    let bytes = imported
                        .bytes
                        .as_deref()
                        .filter(|bytes| !bytes.is_empty())
                        .context("Missing image contents")?;
                    let data = STANDARD.encode(bytes);
                    match self {
                        Self::Codex => {
                            json!({"type": "image", "url": format!("data:{mime};base64,{data}")})
                        }
                        Self::Claude => {
                            json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": data}})
                        }
                    }
                }
                AttachmentKind::Text => {
                    let bytes = imported
                        .bytes
                        .as_deref()
                        .context("Missing text attachment contents")?;
                    text(
                        std::str::from_utf8(bytes)
                            .context("Text attachment contains invalid UTF-8")?,
                    )
                }
                AttachmentKind::File | AttachmentKind::Directory => {
                    let path = attachment
                        .path
                        .as_ref()
                        .context("Missing attachment path")?;
                    let uri = Url::from_file_path(path)
                        .map_err(|()| anyhow::anyhow!("Attachment path must be absolute"))?;
                    // A file URI preserves spaces, newlines and literal # characters without
                    // turning a path into shell syntax or a provider-specific tool permission.
                    let kind = match attachment.kind {
                        AttachmentKind::Directory => "Directory",
                        _ => "File",
                    };
                    text(&format!("{kind}: <{uri}>"))
                }
            };
            blocks.push(block);
        }
        Ok(Value::Array(blocks))
    }
}

fn text(value: &str) -> Value {
    json!({"type": "text", "text": value})
}
