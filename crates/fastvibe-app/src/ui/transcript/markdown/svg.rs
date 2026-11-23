use anyhow::{Context as _, Result, bail};
use pulldown_cmark::{Event, Parser, Tag};
use std::borrow::Cow;

pub(in crate::ui::transcript) fn fragment(source: &str) -> Result<&str> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(source);
    reader.config_mut().check_end_names = false;
    let mut start = None;
    let mut nested = 0usize;
    loop {
        let at = reader.buffer_position() as usize;
        match reader.read_event().context("SVG XML 格式无效")? {
            Event::DocType(_) => bail!("SVG 不支持 DTD"),
            Event::Start(tag) if tag.local_name().as_ref() == "svg" => {
                start.get_or_insert(at);
                nested += 1;
            }
            Event::Empty(tag) if start.is_none() && tag.local_name().as_ref() == "svg" => {
                return Ok(&source[at..reader.buffer_position() as usize]);
            }
            Event::End(tag) if nested > 0 && tag.local_name().as_ref() == "svg" => {
                nested -= 1;
                if nested == 0 {
                    return Ok(&source[start.unwrap_or(at)..reader.buffer_position() as usize]);
                }
            }
            Event::Eof if start.is_some() => bail!("SVG XML 格式无效：缺少 </svg>"),
            Event::Eof => bail!("未找到 SVG 根元素"),
            _ => {}
        }
    }
}

/// Promote a standalone SVG to the standard diagram block. Existing examples
/// and literal text retain their Markdown semantics, including during streaming.
pub(super) fn fence_elements(markdown: &str, live: bool) -> Cow<'_, str> {
    if !markdown.contains("<svg") {
        return Cow::Borrowed(markdown);
    }
    let mut protected = Parser::new(markdown)
        .into_offset_iter()
        .filter_map(|(event, span)| match event {
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => Some(span),
            Event::Start(Tag::HtmlBlock)
                if markdown[span.clone()].trim_start().starts_with("<!--") =>
            {
                Some(span)
            }
            Event::Html(raw) | Event::InlineHtml(raw) if raw.trim_start().starts_with("<!--") => {
                Some(span)
            }
            _ => None,
        })
        .peekable();
    let mut out = String::new();
    let mut rest = 0;
    let mut offset = 0;
    for line in markdown.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        if line_start < rest {
            continue;
        }
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if indent > 3
            || !trimmed.strip_prefix("<svg").is_some_and(|s| {
                s.as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            })
        {
            continue;
        }
        let start = line_start + indent;
        while protected.peek().is_some_and(|s| s.end <= start) {
            protected.next();
        }
        if protected.peek().is_some_and(|s| s.contains(&start)) {
            continue;
        }
        let input = &markdown[start..];
        let closed = fragment(input).ok();
        if closed.is_none() && !live {
            break;
        }
        let svg = closed.unwrap_or(input);
        let ticks = svg
            .as_bytes()
            .split(|&b| b != b'`')
            .map(|s| s.len())
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(3);
        let fence = "`".repeat(ticks);
        out.push_str(&markdown[rest..line_start]);
        out.push_str(&fence);
        out.push_str("svg\n");
        out.push_str(svg);
        rest = start + svg.len();
        if closed.is_none() {
            break;
        }
        out.push('\n');
        out.push_str(&fence);
        out.push('\n');
        let following = &markdown[rest..];
        // Skip the rest of the element's line if it is blank. Prose after
        // the closing tag begins on its own Markdown line.
        let tail = following.trim_start_matches([' ', '\t']);
        rest = markdown.len() - tail.len();
        if let Some(s) = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.strip_prefix('\n'))
        {
            rest = markdown.len() - s.len();
        }
    }
    if rest == 0 {
        return Cow::Borrowed(markdown);
    }
    out.push_str(&markdown[rest..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::fence_elements;
    #[test]
    fn draws_standalone_elements_and_preserves_following_prose_and_delimiters() {
        let input = "Intro\n\n<svg><title>```</title>\n\n<svg/></svg> after\n\n  <svg/>\nDone";
        let safe = fence_elements(input, false);
        assert!(safe.starts_with("Intro\n\n````svg\n"));
        assert!(safe.contains("</svg>\n````\nafter"));
        assert!(safe.ends_with("<svg/>\n```\nDone"));
    }
    #[test]
    fn preserves_examples_comments_and_unfinished_history() {
        let input = "~~~xml\n<svg/>\n~~~\n\n    <svg/>\n\n<!--\n<svg/>\n-->\n\n<svg width='4'>\n";
        assert_eq!(fence_elements(input, false), input);
        let open = fence_elements(input, true);
        assert!(open.ends_with("```svg\n<svg width='4'>\n"));
        assert!(open.starts_with("~~~xml\n<svg/>\n~~~\n\n    <svg/>\n\n<!--\n<svg/>\n-->"));
    }
}
