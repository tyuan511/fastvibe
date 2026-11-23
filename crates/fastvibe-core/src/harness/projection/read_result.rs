//! A text-file read can carry an exact excerpt alongside the human-readable
//! fallback. Combine that excerpt with the other returned blocks in wire order.
use super::{ContentBlock, ToolKind, ToolView, Value, blocks};
use std::{borrow::Cow, fmt::Write as _};

#[derive(PartialEq)]
pub(crate) struct ReadResult {
    pub id: String,
    original: Vec<ContentBlock>,
    output: Vec<ContentBlock>,
}

impl ReadResult {
    pub fn from_frame(frame: &Value) -> Option<Self> {
        let result = &frame["tool_use_result"];
        if frame["type"] != "user" || result["type"] != "text" {
            return None;
        }
        let mut tools = frame["message"]["content"].as_array()?.iter().filter(|b| {
            b["tool_use_id"].is_string()
                && b["type"]
                    .as_str()
                    .is_some_and(|t| t.ends_with("tool_result"))
        });
        let returned = tools.next()?;
        // A message-level excerpt cannot identify its owner in a batch of results.
        if tools.next().is_some() || returned["is_error"] == true {
            return None;
        }
        let id = returned["tool_use_id"].as_str()?.to_owned();
        let file = &result["file"];
        let source = file["content"].as_str()?;
        if source.is_empty() {
            return None;
        }
        let first = match file.get("startLine") {
            None | Some(Value::Null) => 1,
            Some(n) => n.as_u64()?,
        };
        let normalized = to_lf(source);
        let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
        let mut numbered = String::new();
        for (i, line) in body.split('\n').enumerate() {
            if i > 0 {
                numbered.push('\n');
            }
            write!(&mut numbered, "{}\t{line}", first.checked_add(i as u64)?).ok()?;
        }
        let original = blocks(&returned["content"]);
        let mut output = Vec::with_capacity(original.len() + 1);
        let mut excerpt = Some(ContentBlock::text(numbered));
        for block in &original {
            if let ContentBlock::Text { text, citations } = block
                && citations.is_empty()
            {
                let raw = to_lf(text);
                if echoes(&raw, body, first) {
                    output.extend(excerpt.take());
                    continue;
                }
                if reminder(&raw) {
                    continue;
                }
            }
            output.push(block.clone());
        }
        if let Some(excerpt) = excerpt {
            output.insert(0, excerpt);
        }
        Some(Self {
            id,
            original,
            output,
        })
    }

    pub fn matches(&self, tool: &ToolView) -> bool {
        tool.id == self.id && tool.kind == ToolKind::Read && tool.output == self.original
    }

    pub fn apply(&self, tool: &mut ToolView) -> bool {
        if !self.matches(tool) {
            return false;
        }
        let mirrored = tool
            .combined_output
            .as_deref()
            .is_some_and(|s| tool.output_represents(s));
        if !mirrored && tool.output == self.output {
            return false;
        }
        if mirrored {
            tool.combined_output = None;
        }
        tool.output.clone_from(&self.output);
        true
    }
}

fn to_lf(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        text.into()
    }
}

fn reminder(text: &str) -> bool {
    let mut rest = text.trim();
    if rest.is_empty() {
        return false;
    }
    while let Some(body) = rest.strip_prefix("<system-reminder>") {
        let Some((_, after)) = body.split_once("</system-reminder>") else {
            return false;
        };
        rest = after.trim();
    }
    rest.is_empty()
}

fn echoes(text: &str, body: &str, first: u64) -> bool {
    // Match the actual file first. A file can itself contain reminder tags,
    // code fences, numbered columns or a trailing empty line.
    if let Some(extra) = text.strip_prefix(body)
        && (extra.trim().is_empty() || (extra.starts_with('\n') && reminder(extra)))
    {
        return true;
    }
    let mut rest = text;
    for (i, source) in body.split('\n').enumerate() {
        let (row, tail) = rest.split_once('\n').unwrap_or((rest, ""));
        let row = row.trim_start_matches([' ', '\t']);
        let end = row.bytes().take_while(u8::is_ascii_digit).count();
        if end == 0
            || row[..end].parse::<u64>().ok() != first.checked_add(i as u64)
            || row[end..]
                .strip_prefix('\t')
                .or_else(|| row[end..].strip_prefix('→'))
                != Some(source)
        {
            return false;
        }
        rest = tail;
    }
    rest.trim().is_empty() || reminder(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(source: &str, start: Value, returned: Value) -> Value {
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"read","content":returned}]},
               "tool_use_result":{"type":"text","file":{"startLine":start,"content":source}}})
    }

    #[test]
    fn exact_file_survives_reminder_markup_and_keeps_neighboring_blocks() {
        let source = "<system-reminder>file text</system-reminder>\r\n```";
        let picture = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"eA=="}});
        let cited =
            json!({"type":"text","text":"reference","citations":[{"url":"https://example.org"}]});
        let values = json!([picture,
            {"type":"text","text":format!("{source}\r\n<system-reminder>runtime note</system-reminder>")},
            {"type":"text","text":"separate diagnostic"},cited, {"type":"text","text":"<system-reminder>another note</system-reminder>"}]);
        let read = ReadResult::from_frame(&frame(source, json!(13), values.clone())).unwrap();
        let mut t = ToolView::new("read".into());
        t.kind = ToolKind::Read;
        t.output = blocks(&values);
        t.combined_output = Some(values.to_string());
        assert!(read.apply(&mut t));
        assert_eq!(
            t.output,
            blocks(&json!([picture,
            {"type":"text","text":"13\t<system-reminder>file text</system-reminder>\n14\t```"},
            {"type":"text","text":"separate diagnostic"}, cited]))
        );
        assert!(t.combined_output.is_none());
        assert!(!read.apply(&mut t));
    }

    #[test]
    fn file_excerpt_requires_one_successful_owner_and_valid_line_numbers() {
        let raw = frame("one\ntwo\n", json!(2), json!("2\tone\n3→two"));
        let returned = &raw["message"]["content"][0]["content"];
        let read = ReadResult::from_frame(&raw).unwrap();
        let mut other = ToolView::new("other call".into());
        other.kind = ToolKind::Read;
        other.output = blocks(returned);
        assert!(!read.apply(&mut other));
        other.id = read.id.clone();
        other.kind = ToolKind::Command;
        assert!(!read.apply(&mut other));
        other.kind = ToolKind::Read;
        other.output = vec![ContentBlock::text("new snapshot")];
        assert!(!read.apply(&mut other));
        for invalid in [json!(-2), json!("2"), json!(u64::MAX)] {
            assert!(
                ReadResult::from_frame(&frame("one\ntwo", invalid, returned.clone())).is_none()
            );
        }
        let mut error = raw.clone();
        error["message"]["content"][0]["is_error"] = json!(true);
        assert!(ReadResult::from_frame(&error).is_none());
        let mut batch = raw;
        batch["message"]["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"tool_result","tool_use_id":"another","content":"next"}));
        assert!(ReadResult::from_frame(&batch).is_none());
    }
}
