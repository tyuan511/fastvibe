//! Presentation of already-recorded command and file-read results, for live and replay.
use fastvibe_core::harness::{
    ToolStatus,
    model::{ContentBlock, ToolKind, ToolView},
};
use std::{borrow::Cow, ops::Range};

pub fn command(tool: &ToolView) -> Option<&str> {
    tool.command
        .as_deref()
        .or_else(|| {
            if super::effective_tool_kind(tool) == fastvibe_core::harness::model::ToolKind::Mcp {
                return None;
            }
            let input = tool.input.as_ref()?;
            input["command"].as_str().or_else(|| input["cmd"].as_str())
        })
        .filter(|s| !s.trim().is_empty())
}

pub fn long_command(command: &str) -> bool {
    command.contains(['\n', '\r']) || command.encode_utf16().nth(60).is_some()
}

pub fn read_path(tool: &ToolView) -> Option<&str> {
    tool.input
        .as_ref()
        .and_then(|v| v["file_path"].as_str().or_else(|| v["path"].as_str()))
        .or_else(|| tool.files.first().map(|f| f.path.as_str()))
}

/// Return only the body of a single fenced result. Separate blocks and prose
/// that merely contains a fence remain one Markdown document.
fn fence_body(text: &str) -> Option<&str> {
    let mut trimmed = text.trim_end_matches(['\r', '\n', ' ', '\t']);
    let (first, rest) = loop {
        let (line, rest) = trimmed.split_once('\n')?;
        if !line.trim().is_empty() {
            break (line, rest);
        }
        trimmed = rest;
    };
    let opener = first.trim_start_matches(' ');
    if first.len() - opener.len() > 3 {
        return None;
    }
    let first = opener;
    let marker = *first.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let n = first.bytes().take_while(|b| *b == marker).count();
    if n < 3 || marker == b'`' && first[n..].contains('`') {
        return None;
    }
    let closes = |line: &str| {
        let line = line.trim_end_matches([' ', '\t', '\r']);
        let fence = line.trim_start_matches(' ');
        line.len() - fence.len() <= 3 && fence.len() >= n && fence.bytes().all(|b| b == marker)
    };
    let (body, last) = rest.rsplit_once('\n').unwrap_or(("", rest));
    (closes(last) && !body.lines().any(closes)).then(|| body.strip_suffix('\r').unwrap_or(body))
}

fn unfence(text: &str) -> &str {
    fence_body(text).unwrap_or(text)
}

pub fn fenced_source(text: &str, info: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2)
        + 1;
    let fence = "`".repeat(longest);
    format!("{fence}{info}\n{text}\n{fence}")
}

fn file_language(path: Option<&str>) -> String {
    path.and_then(|s| {
        s.rsplit(['/', '\\'])
            .next()?
            .rsplit_once('.')
            .map(|(_, ext)| ext)
    })
    .filter(|ext| {
        !ext.is_empty()
            && ext
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+#_-".contains(c))
    })
    .unwrap_or("text")
    .to_ascii_lowercase()
}

pub struct ReadCode {
    pub start: u64,
    pub text: String,
    language: String,
}

impl ReadCode {
    pub fn markdown(&self) -> String {
        fenced_source(
            &self.text,
            &format!("{} startLine={}", self.language, self.start),
        )
    }
}

pub fn numbered_read(output: &str, path: Option<&str>) -> Option<ReadCode> {
    let mut source = String::new();
    let mut start = None;
    for (i, line) in unfence(output).lines().enumerate() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        let n = trimmed[..digits].parse::<u64>().ok()?;
        let tail = &trimmed[digits..];
        let code = tail.strip_prefix('\t').or_else(|| tail.strip_prefix('→'))?;
        if start.get_or_insert(n).checked_add(i as u64)? != n {
            return None;
        }
        if i > 0 {
            source.push('\n');
        }
        source.push_str(code);
    }
    Some(ReadCode {
        start: start?,
        text: source,
        language: file_language(path),
    })
}

/// Each text result owns its section and clipboard payload. Source from a file
/// or command stays literal even when it happens to contain Markdown syntax.
#[derive(Clone, Copy)]
pub enum ResultFormat<'a> {
    Markdown,
    Literal,
    File(Option<&'a str>),
    Json,
}

impl<'a> ResultFormat<'a> {
    pub fn for_tool(kind: &ToolKind, tool: &'a ToolView) -> Self {
        match kind {
            ToolKind::Read => Self::File(read_path(tool)),
            ToolKind::ListFiles => Self::Literal,
            ToolKind::Search
                if tool.command.is_some() || matches!(tool.name.as_str(), "Grep" | "Glob") =>
            {
                Self::Literal
            }
            _ => Self::Markdown,
        }
    }

    pub fn present(self, text: &str) -> ResultText<'_> {
        if let Self::File(path) = self
            && let Some(code) = numbered_read(text, path)
        {
            return ResultText {
                markdown: code.markdown().into(),
                copy: code.text.into(),
            };
        }
        if matches!(self, Self::Markdown) {
            return ResultText {
                markdown: text.into(),
                copy: unfence(text).into(),
            };
        }
        let language = match self {
            Self::File(path) => file_language(path),
            Self::Json => "json".into(),
            _ => String::new(),
        };
        ResultText {
            markdown: fenced_source(text, &language).into(),
            copy: text.into(),
        }
    }
}

pub struct ResultText<'a> {
    pub markdown: Cow<'a, str>,
    pub copy: Cow<'a, str>,
}

#[derive(Debug, PartialEq)]
pub enum ResultPart<'a> {
    Block(usize, &'a ContentBlock),
    Failure(Cow<'a, str>),
    Stdout(&'a str),
    Stderr(&'a str),
    Combined(&'a str),
}

pub fn result_blocks(tool: &ToolView) -> impl Iterator<Item = ResultPart<'_>> {
    tool.output
        .iter()
        .enumerate()
        .filter(|(_, b)| !matches!(b, ContentBlock::Text { text, citations } if text.is_empty() && citations.is_empty()))
        .map(|(i, block)| ResultPart::Block(i, block))
}

fn matches_streams(text: &str, stdout: Option<&str>, stderr: Option<&str>) -> bool {
    if Some(text) == stdout || Some(text) == stderr {
        return true;
    }
    stdout.zip(stderr).is_some_and(|(out, err)| {
        text.strip_prefix(out)
            .is_some_and(|rest| rest == err || rest.strip_prefix('\n') == Some(err))
    })
}

fn combined_result<'a>(
    tool: &'a ToolView,
    stdout: Option<&str>,
    stderr: Option<&str>,
) -> Option<&'a str> {
    tool.combined_output.as_deref().filter(|text| {
        !text.is_empty() && !matches_streams(text, stdout, stderr) && !tool.output_represents(text)
    })
}

pub fn result_parts(tool: &ToolView) -> Vec<ResultPart<'_>> {
    let mut parts: Vec<_> = result_blocks(tool).collect();
    let out = tool.stdout.as_deref().filter(|s| !s.is_empty());
    let err = tool.stderr.as_deref().filter(|s| !s.is_empty());
    // Explicit streams are literal, even when the command printed a valid content envelope.
    let printed_as_block = |s: &str| {
        tool.output
            .iter()
            .any(|b| matches!(b, ContentBlock::Text { text, .. } if text == s))
    };
    if let Some(text) = out.filter(|s| !printed_as_block(s)) {
        parts.push(ResultPart::Stdout(text));
    }
    if let Some(err) = err.filter(|s| !printed_as_block(s)) {
        parts.push(ResultPart::Stderr(err));
    }
    if let Some(text) = combined_result(tool, out, err) {
        parts.push(ResultPart::Combined(text));
    }
    if let Some(message) = tool.mcp_failure_result() {
        parts.push(ResultPart::Failure(message));
    }
    parts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Red,
    Green,
    Dim,
    Bold,
}
#[derive(Default)]
pub struct Printed {
    pub text: String,
    pub styles: Vec<(Range<usize>, Tone)>,
    tone: Option<Tone>,
}

impl vte::Perform for Printed {
    fn print(&mut self, c: char) {
        let from = self.text.len();
        self.text.push(c);
        if let Some(tone) = self.tone {
            if let Some((run, previous)) = self.styles.last_mut()
                && *previous == tone
                && run.end == from
            {
                run.end = self.text.len();
            } else {
                self.styles.push((from..self.text.len(), tone));
            }
        }
    }
    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\t' | b'\n') {
            self.print(char::from(byte));
        }
    }
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore || !intermediates.is_empty() || action != 'm' {
            return;
        }
        let mut codes = params.iter();
        while let Some(parameter) = codes.next() {
            match parameter.first().copied().unwrap_or(0) {
                0 | 22 | 39 => self.tone = None,
                1 => self.tone = self.tone.or(Some(Tone::Bold)),
                2 | 90 => self.tone = Some(Tone::Dim),
                31 | 91 => self.tone = Some(Tone::Red),
                32 | 92 => self.tone = Some(Tone::Green),
                38 | 48 | 58 if parameter.len() == 1 => match codes.next() {
                    Some([2]) => {
                        codes.nth(2);
                    }
                    Some([5]) => {
                        codes.next();
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

impl Printed {
    pub fn parse(text: &str) -> Self {
        let mut printed = Self::default();
        let text = if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(text)
        };
        vte::Parser::new().advance(&mut printed, text.as_bytes());
        printed
    }
    /// Byte start of the tail and number of earlier lines. Keep intentional blank lines.
    pub fn tail(&self, start: usize, end: usize) -> (usize, usize) {
        let body = &self.text[start..end];
        let Some((cut, _)) = body.rmatch_indices('\n').nth(11) else {
            return (start, 0);
        };
        (
            start + cut + 1,
            body[..=cut].bytes().filter(|b| *b == b'\n').count(),
        )
    }
}

pub struct ShellResult<'a> {
    pub extras: Vec<ResultPart<'a>>,
    pub printed: Printed,
    pub body: Range<usize>,
    pub exit: Option<i64>,
    pub failed: bool,
}

impl<'a> ShellResult<'a> {
    pub fn from_tool(tool: &'a ToolView) -> Self {
        let stdout = tool.stdout.as_deref().filter(|s| !s.is_empty());
        let stderr = tool.stderr.as_deref().filter(|s| !s.is_empty());
        let first_text = match tool.output.first() {
            Some(ContentBlock::Text { text, citations })
                if !text.is_empty() && citations.is_empty() =>
            {
                Some(unfence(text))
            }
            _ => None,
        };
        let mut combined = combined_result(tool, stdout, stderr);
        // Older shell snapshots can contain type-only placeholders for an attachment.
        let placeholder = |s: &str| {
            tool.output
                .iter()
                .any(|b| matches!(b, ContentBlock::Unsupported { .. }))
                && type_only_envelope(s)
        };
        combined = combined.filter(|s| !placeholder(s));
        let typed = stdout.is_some() || stderr.is_some();
        let primary = first_text.filter(|text| {
            if !typed {
                return true;
            }
            // The printable fallback may include an exit header and a trailing newline.
            let body = text
                .split_once('\n')
                .filter(|(line, _)| exit_line(line.trim_end_matches('\r')).is_some())
                .map_or(*text, |(_, body)| body);
            matches_streams(
                body.trim_end_matches(['\r', '\n']),
                stdout.map(|s| s.trim_end_matches(['\r', '\n'])),
                stderr.map(|s| s.trim_end_matches(['\r', '\n'])),
            )
        });
        let raw = match (stdout, stderr) {
            (Some(out), Some(err)) => Cow::Owned(format!(
                "{out}{}{err}",
                if out.ends_with(['\n', '\r']) {
                    ""
                } else {
                    "\n"
                }
            )),
            (Some(s), None) | (None, Some(s)) => Cow::Borrowed(s),
            (None, None) => Cow::Borrowed(
                primary
                    .or_else(|| combined.take())
                    .or_else(|| {
                        tool.error
                            .as_deref()
                            .filter(|s| !tool.output_represents(s) && !placeholder(s))
                    })
                    .unwrap_or(""),
            ),
        };
        // A shell consumes only its printed output. Keep all other blocks in wire order,
        // including ordinary text following a picture or annotation.
        let mut extras: Vec<_> = result_blocks(tool)
            .filter(|part| primary.is_none() || !matches!(part, ResultPart::Block(0, _)))
            .collect();
        if let Some(other) = combined {
            extras.push(ResultPart::Combined(other));
        }
        let printed = Printed::parse(&raw);
        let first = printed.text.split('\n').next().unwrap_or("");
        let stated = exit_line(first);
        let start = if stated.is_some() {
            (first.len() + 1).min(printed.text.len())
        } else {
            0
        };
        let end = printed
            .text
            .strip_suffix('\n')
            .unwrap_or(&printed.text)
            .len()
            .max(start);
        let exit = tool
            .exit_code
            .or(stated)
            .or_else(|| {
                tool.output.iter().find_map(|b| match b {
                    ContentBlock::Text { text, .. } => exit_line(text.lines().next()?),
                    _ => None,
                })
            })
            .or_else(|| tool.error.as_deref()?.lines().next().and_then(exit_line));
        let failed = tool.display_status() == ToolStatus::Failed
            || (!matches!(tool.status, ToolStatus::Stopped | ToolStatus::Interrupted)
                && exit.is_some_and(|n| n != 0));
        Self {
            extras,
            printed,
            body: start..end,
            exit,
            failed,
        }
    }
}

fn type_only_envelope(s: &str) -> bool {
    let type_only = |v: &serde_json::Value| {
        v.as_object().is_some_and(|o| {
            o.len() == 1 && o.get("type").is_some_and(serde_json::Value::is_string)
        })
    };
    match serde_json::from_str::<serde_json::Value>(s) {
        Ok(serde_json::Value::Array(items)) => !items.is_empty() && items.iter().all(type_only),
        Ok(item) => type_only(&item),
        Err(_) => false,
    }
}

fn exit_line(line: &str) -> Option<i64> {
    line.strip_prefix("Error: ")
        .unwrap_or(line)
        .strip_prefix("Exit code ")
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tail_preserves_blank_lines_and_color_across_the_fold() {
        for count in [1usize, 12, 13, 50] {
            let mut tool = ToolView::new("cmd".into());
            let lines = (1..=count)
                .map(|i| {
                    if i == 5 {
                        String::new()
                    } else {
                        format!("行{i}")
                    }
                })
                .collect::<Vec<_>>();
            tool.combined_output = Some(format!("\x1b[32m{}\x1b[0m\r\n", lines.join("\r\n")));
            let result = ShellResult::from_tool(&tool);
            let (start, earlier) = result.printed.tail(result.body.start, result.body.end);
            assert_eq!(earlier, count.saturating_sub(12));
            assert_eq!(
                &result.printed.text[start..result.body.end],
                lines[earlier..].join("\n")
            );
            assert_eq!(result.printed.styles, [(0..result.body.end, Tone::Green)]);
            assert_eq!(result.exit, None);
        }
    }

    #[test]
    fn printed_output_ignores_terminal_controls_and_extended_colors() {
        let output = Printed::parse(
            "\x1b]8;;https://example.org\x07link\x1b]8;;\x1b\\\x1b[2K\r\n\x1b[31m错\x1b[0m\t\x1b[38;2;31;32;2mplain\x1b[1mB\x1b[22m\x1b[90mǍ\x1b[0m\rafter",
        );
        assert_eq!(output.text, "link\n错\tplainBǍ\nafter");
        assert_eq!(
            output
                .styles
                .iter()
                .map(|(r, t)| (&output.text[r.clone()], *t))
                .collect::<Vec<_>>(),
            [("错", Tone::Red), ("B", Tone::Bold), ("Ǎ", Tone::Dim)]
        );
    }

    #[test]
    fn native_streams_prefer_typed_output_and_keep_the_known_exit_code() {
        let mut t = ToolView::new("tool".into());
        t.output = vec![ContentBlock::text("Error: Exit code 42\nerr")];
        t.combined_output = Some(r#"[{"type":"text","text":"Error: Exit code 42\nerr"}]"#.into());
        t.stdout = Some("out\n".into());
        t.stderr = Some("err\n".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(result.exit, Some(42));
        assert!(result.failed);
        assert_eq!(&result.printed.text[result.body], "out\nerr");
        t.stdout = None;
        t.stderr = None;
        let result = ShellResult::from_tool(&t);
        assert_eq!(&result.printed.text[result.body], "err");
        t.output.clear();
        t.combined_output = Some(String::new());
        t.error = Some("Exit code 7".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(result.exit, Some(7));
        assert!(result.body.is_empty());
        t.error = Some("permission denied".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(&result.printed.text[result.body], "permission denied");
        t.output = vec![ContentBlock::Unsupported {
            kind: "attachment".into(),
        }];
        t.combined_output = Some(r#"[{"type":"image"}]"#.into());
        t.error = t.combined_output.clone();
        assert!(ShellResult::from_tool(&t).body.is_empty());
        t.combined_output = Some("diagnostic alongside attachment".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(
            &result.printed.text[result.body],
            "diagnostic alongside attachment"
        );
    }

    #[test]
    fn file_reads_keep_source_indent_number_and_embedded_fences() {
        let read = numbered_read(
            "```text\r\n  118\t  fn 示例() {\r\n119→\t```\r\n120\t}\r\n```\r\n",
            Some("目录/mód.RS"),
        )
        .unwrap();
        assert_eq!(read.start, 118);
        assert_eq!(read.text, "  fn 示例() {\n\t```\n}");
        assert_eq!(
            read.markdown(),
            "````rs startLine=118\n  fn 示例() {\n\t```\n}\n````"
        );
        for other in [
            "",
            "12 words",
            "2\tfirst\n4\tgap",
            "```\n1\tline\n```\n```\n2\tline\n```",
        ] {
            assert!(numbered_read(other, None).is_none());
        }
        assert_eq!(unfence("```text\n```"), "");
    }

    #[test]
    fn copy_strips_only_one_complete_markdown_fence_and_keeps_literal_source() {
        for (document, copy) in [
            (
                "\r\n   ~~~~rs\r\n  fn 示例() {\r\n~~~\r\n}\r\n\r\n   ~~~~~\r\n",
                "  fn 示例() {\r\n~~~\r\n}\r\n",
            ),
            ("````text\n\n\tends in ```\n````", "\n\tends in ```"),
            ("~~~\n~~~", ""),
        ] {
            let result = ResultFormat::Markdown.present(document);
            assert_eq!(result.markdown, document);
            assert_eq!(result.copy, copy);
        }
        for document in [
            "```\na\n```\n```\nb\n```",
            "intro\n```\na\n```",
            "```\na\n~~~",
            "    ```\na\n    ```",
            "~~~\na",
            "```invalid`info\na\n```",
        ] {
            assert_eq!(ResultFormat::Markdown.present(document).copy, document);
        }
        let document = "# Heading\n![image](local.png)\n```";
        for format in [
            ResultFormat::Literal,
            ResultFormat::File(Some("demo.md")),
            ResultFormat::Json,
        ] {
            let result = format.present(document);
            assert!(result.markdown.starts_with("````"));
            assert_eq!(fence_body(&result.markdown), Some(document));
            assert_eq!(result.copy, document);
        }
        let source = "3\tfirst\n7\tother";
        let result = ResultFormat::File(Some("demo.rs")).present(source);
        assert_eq!(result.copy, source);
        assert!(result.markdown.starts_with("```rs\n"));
    }

    #[test]
    fn distinct_streams_and_ordered_blocks_survive_compatibility_copies() {
        let mut t = ToolView::new("tool".into());
        t.output = vec![
            ContentBlock::text("first"),
            ContentBlock::text(""),
            ContentBlock::text("first"),
        ];
        t.stdout = Some("stdout".into());
        t.stderr = Some("stderr".into());
        let diagnostic = r#"{"type":"text","text":"independent"}"#;
        t.combined_output = Some(diagnostic.into());
        assert_eq!(
            result_parts(&t),
            [
                ResultPart::Block(0, &t.output[0]),
                ResultPart::Block(2, &t.output[2]),
                ResultPart::Stdout("stdout"),
                ResultPart::Stderr("stderr"),
                ResultPart::Combined(diagnostic),
            ]
        );
        for already_shown in [
            "stdout",
            "stderr",
            "stdout\nstderr",
            "first",
            r#"[{"type":"text","text":"first"},{"type":"text","text":""},{"type":"text","text":"first"}]"#,
        ] {
            t.combined_output = Some(already_shown.into());
            assert_eq!(result_parts(&t).len(), 4);
        }
        t.stderr = Some("stdout".into());
        assert!(matches!(
            result_parts(&t).last(),
            Some(ResultPart::Stderr("stdout"))
        ));
    }

    #[test]
    fn shell_extras_keep_the_original_position_of_text_and_media() {
        let mut t = ToolView::new("cmd".into());
        t.output = vec![
            ContentBlock::text("first"),
            ContentBlock::Structured(json!({"a": 42})),
            ContentBlock::text("first"),
        ];
        t.combined_output = Some("extra note".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(&result.printed.text[result.body], "first");
        assert_eq!(
            result.extras,
            [
                ResultPart::Block(1, &t.output[1]),
                ResultPart::Block(2, &t.output[2]),
                ResultPart::Combined("extra note"),
            ]
        );
        t.stdout = Some("recorded".into());
        let result = ShellResult::from_tool(&t);
        assert_eq!(&result.printed.text[result.body], "recorded");
        assert!(matches!(
            result.extras.as_slice(),
            [
                ResultPart::Block(0, _),
                ResultPart::Block(1, _),
                ResultPart::Block(2, _),
                ResultPart::Combined(_)
            ]
        ));
        t.output.remove(0);
        t.stdout = None;
        t.combined_output = None;
        let result = ShellResult::from_tool(&t);
        assert!(result.body.is_empty());
        assert_eq!(
            result.extras,
            [
                ResultPart::Block(0, &t.output[0]),
                ResultPart::Block(1, &t.output[1])
            ]
        );
    }

    #[test]
    fn command_detail_uses_one_line_title_until_the_reference_threshold() {
        assert!(!long_command(&"界".repeat(60)));
        assert!(long_command(&"界".repeat(61)));
        assert!(!long_command(&"🦊".repeat(30)));
        assert!(long_command("pwd\necho"));
        let mut t = ToolView::new("id".into());
        t.input = Some(json!({"cmd":"pwd"}));
        assert_eq!(command(&t), Some("pwd"));
        t.command = Some("echo".into());
        assert_eq!(command(&t), Some("echo"));
    }
}
