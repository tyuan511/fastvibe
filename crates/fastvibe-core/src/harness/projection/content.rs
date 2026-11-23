use super::super::protocol::string;
use super::*;

impl ToolView {
    /// A saved MCP failure may predate typed error results. Preserve the error
    /// as Markdown once, alongside any partial output the tool already produced.
    pub fn mcp_failure_result(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        if !(self.kind == ToolKind::Mcp
            || self.kind == ToolKind::Other && self.name.starts_with("mcp__"))
        {
            return None;
        }
        let raw = self.error.as_deref()?;
        let already_shown = |text: &str| {
            self.output_represents(text)
                || [&self.stdout, &self.stderr, &self.combined_output]
                    .iter()
                    .any(|s| s.as_deref() == Some(text))
        };
        if raw.trim().is_empty() || already_shown(raw) {
            return None;
        }
        if raw.trim_start().starts_with('{')
            && let Ok(value) = serde_json::from_str::<Value>(raw)
            && let Some(message) = super::super::codex::problem_text(&value)
        {
            return (!already_shown(&message)).then_some(Cow::Owned(message));
        }
        Some(Cow::Borrowed(raw))
    }

    /// Compatibility events may stringify an entire rich result before its typed
    /// frame arrives. Keep the content blocks as the display copy on new runs.
    pub(super) fn set_result_blocks(&mut self, payload: &Value, output: Vec<ContentBlock>) {
        if (payload.is_array() || payload.is_object())
            && self.combined_output.is_some()
            && self.combined_output == super::super::codex::display(payload)
        {
            if output.is_empty()
                && self.error == self.combined_output
                && self.status == ToolStatus::Failed
            {
                self.error = None;
            }
            self.combined_output = None;
        }
        self.output = output;
    }

    /// Older snapshots carry the same result twice, once as text or wire JSON
    /// and once as content blocks. Keep unrelated stdout and diagnostics.
    pub fn output_represents(&self, text: &str) -> bool {
        if self.output.is_empty() && self.kind != ToolKind::Mcp {
            return false;
        }
        if self
            .output
            .iter()
            .any(|b| matches!(b, ContentBlock::Text {text: value, ..} if value == text))
        {
            return true;
        }
        let structured = matches!(self.output.as_slice(), [ContentBlock::Structured(_)]);
        if !structured && !text.trim_start().starts_with(['[', '{']) {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        if matches!(self.output.as_slice(), [ContentBlock::Structured(v)] if v == &value) {
            return true;
        }
        // Codex wraps MCP results in {content, structuredContent}. A Claude
        // result or a dynamic tool may instead carry a single block or an array.
        let content = if mcp_content_envelope(&value) {
            mcp_result_blocks(&value)
        } else {
            blocks(&value)
        };
        content == self.output
    }
}

pub(super) fn mcp_result_blocks(result: &Value) -> Vec<ContentBlock> {
    let mut output = blocks(&result["content"]);
    if !result["structuredContent"].is_null() {
        output.push(ContentBlock::Structured(
            result["structuredContent"].clone(),
        ));
    }
    output
}

pub(super) fn mcp_content_envelope(value: &Value) -> bool {
    value.as_object().is_some_and(|o| {
        (o.contains_key("content") || o.contains_key("structuredContent"))
            && o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "content" | "structuredContent" | "isError" | "_meta"
                )
            })
    })
}

pub(super) fn token_usage(v: &Value) -> TokenUsage {
    TokenUsage {
        input: v["inputTokens"].as_u64().or(v["input_tokens"].as_u64()),
        output: v["outputTokens"].as_u64().or(v["output_tokens"].as_u64()),
        reasoning: v["reasoningOutputTokens"]
            .as_u64()
            .or(v["reasoning_tokens"].as_u64()),
        cache_read: v["cachedInputTokens"]
            .as_u64()
            .or(v["cache_read_input_tokens"].as_u64())
            .or(v["cacheReadInputTokens"].as_u64()),
        cache_write: v["cacheWriteInputTokens"]
            .as_u64()
            .or(v["cache_creation_input_tokens"].as_u64())
            .or(v["cacheCreationInputTokens"].as_u64()),
        total: v["totalTokens"].as_u64().or(v["total_tokens"].as_u64()),
    }
}
pub(super) fn usage_view(id: String, scope: UsageScope, v: &Value) -> UsageView {
    UsageView {
        id,
        scope,
        model: None,
        tokens: token_usage(v),
        cost_usd: None,
        context_window: None,
        max_output_tokens: None,
        duration_ms: None,
    }
}
pub(super) fn task_state(s: &str) -> TaskState {
    match s {
        "pending" | "pendingInit" => TaskState::Pending,
        "running" | "inProgress" | "in_progress" | "started" => TaskState::Running,
        "completed" | "success" => TaskState::Completed,
        "failed" | "error" | "errored" => TaskState::Failed,
        "stopped" | "killed" | "cancelled" | "shutdown" => TaskState::Stopped,
        "paused" => TaskState::Paused,
        "blocked" => TaskState::Blocked,
        "deleted" => TaskState::Deleted,
        "interrupted" => TaskState::Interrupted,
        _ => TaskState::Unknown,
    }
}
pub(super) fn citation(v: &Value) -> Citation {
    Citation {
        title: string(&v["title"]).or_else(|| string(&v["document_title"])),
        url: string(&v["url"]),
        text: string(&v["cited_text"]).or_else(|| string(&v["text"])),
        file_id: string(&v["file_id"]),
        document_index: v["document_index"].as_u64(),
        start: v["start_char_index"]
            .as_u64()
            .or(v["start_page_number"].as_u64())
            .or(v["start_block_index"].as_u64()),
        end: v["end_char_index"]
            .as_u64()
            .or(v["end_page_number"].as_u64())
            .or(v["end_block_index"].as_u64()),
        location: string(&v["type"]),
    }
}
pub(super) fn resource(v: &Value) -> Option<Resource> {
    let s = if v["source"].is_object() {
        &v["source"]
    } else {
        v
    };
    let media = string(&s["media_type"])
        .or_else(|| string(&s["mimeType"]))
        .or_else(|| string(&v["mimeType"]));
    let source = if let Some(data) = s["data"].as_str().or_else(|| s["blob"].as_str()) {
        ResourceSource::Inline {
            media_type: media
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into()),
            data: data.into(),
        }
    } else if let Some(url) = s["url"]
        .as_str()
        .or_else(|| v["image_url"].as_str())
        .or_else(|| v["image_url"]["url"].as_str())
        .or_else(|| v["imageUrl"].as_str())
        .or_else(|| v["audio_url"].as_str())
        .or_else(|| s["uri"].as_str())
    {
        ResourceSource::from_uri(url)
    } else if let Some(id) = string(&s["file_id"]).or_else(|| string(&v["fileId"])) {
        ResourceSource::Id(id)
    } else if let Some(path) = string(&s["path"]) {
        ResourceSource::Path(path)
    } else if let Some(text) = string(&s["text"]) {
        ResourceSource::Text(text)
    } else if s["content"].is_array() {
        ResourceSource::Content(blocks(&s["content"]))
    } else {
        return None;
    };
    Some(Resource {
        source,
        name: string(&v["name"]).or_else(|| string(&v["title"])),
        media_type: media,
        inline_text: string(&s["text"]),
    })
}
pub(super) fn blocks(v: &Value) -> Vec<ContentBlock> {
    if let Some(text) = v.as_str() {
        return vec![ContentBlock::text(text)];
    }
    if let Some(items) = v.as_array() {
        return items.iter().flat_map(blocks).collect();
    }
    if v.is_null() {
        return vec![];
    }
    let typ = v["type"].as_str().unwrap_or("");
    vec![match typ {
        "text" | "inputText" | "input_text" | "output_text" => ContentBlock::Text {
            text: v["text"].as_str().unwrap_or("").into(),
            citations: v["citations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(citation)
                .collect(),
        },
        "thinking" => ContentBlock::Thinking {
            text: v["thinking"].as_str().unwrap_or("").into(),
            signature: string(&v["signature"]),
        },
        "redacted_thinking" => ContentBlock::RedactedThinking {
            data: v["data"].as_str().unwrap_or("").into(),
        },
        "image" | "image_url" | "inputImage" | "input_image" | "localImage" => resource(v)
            .map(ContentBlock::Image)
            .unwrap_or_else(|| ContentBlock::Unsupported { kind: typ.into() }),
        "audio" | "input_audio" | "localAudio" => resource(v)
            .map(ContentBlock::Audio)
            .unwrap_or_else(|| ContentBlock::Unsupported { kind: typ.into() }),
        "document" | "file" | "resource_link" => resource(v)
            .map(ContentBlock::File)
            .unwrap_or_else(|| ContentBlock::Unsupported { kind: typ.into() }),
        "resource" => resource(&v["resource"])
            .map(ContentBlock::File)
            .unwrap_or_else(|| ContentBlock::Unsupported {
                kind: "resource".into(),
            }),
        "" => ContentBlock::Structured(v.clone()),
        _ => ContentBlock::Unsupported { kind: typ.into() },
    }]
}
