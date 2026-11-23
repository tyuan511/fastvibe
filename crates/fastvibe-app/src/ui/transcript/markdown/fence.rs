use gpui_kit::component::FocusableExt;
pub(super) mod commands;
mod diagram;
use super::*;
use gpui_kit::base::text::{MarkdownNode, MarkdownParseContext, markdown_ast};
use gpui_kit::component::Selectable;
use std::{
    borrow::Cow,
    sync::{Mutex, OnceLock},
};

pub(super) const NAME: &str = "transcript-code";
const COLLAPSE_AT: usize = 20;
const PREVIEW_LINES: usize = 7;
fn code_size(size: TextSize) -> Pixels {
    px(size.prose() - 2.5)
}

struct Fence {
    language: SharedString,
    command: Option<crate::ui::terminal::reply::Command>,
    file: Option<SharedString>,
    start_line: u64,
    complete: bool,
    source: SharedString,
    full: CodeBody,
    preview: Option<CodeBody>,
}

struct CodeBody {
    text: SharedString,
    lines: usize,
    markdown: OnceLock<SharedString>,
    natural_width: Mutex<Option<(SharedString, Pixels, Pixels)>>,
}

impl CodeBody {
    fn new(text: SharedString, lines: usize) -> Self {
        Self {
            text,
            lines,
            markdown: OnceLock::new(),
            natural_width: Mutex::default(),
        }
    }

    fn width(
        &self,
        mono: &SharedString,
        font_size: Pixels,
        run: &TextRun,
        window: &Window,
    ) -> Pixels {
        let mut width = self
            .natural_width
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some((family, cached_size, width)) = width.as_ref()
            && family == mono
            && *cached_size == font_size
        {
            return *width;
        }
        let measured = window
            .text_system()
            .shape_text(
                self.text.clone(),
                font_size,
                std::slice::from_ref(run),
                None,
                None,
            )
            .map(|lines| {
                lines
                    .iter()
                    .map(|line| line.unwrapped_layout.width)
                    .fold(px(0.), Pixels::max)
            })
            .unwrap_or_default();
        *width = Some((mono.clone(), font_size, measured));
        measured
    }
}

// Each attribute is scanned once so a quoted filename may contain spaces.
fn attributes(mut input: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        input = input.trim_start();
        if input.is_empty() {
            return None;
        }
        let end = input
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(input.len());
        let key = &input[..end];
        input = &input[end..];
        if let Some(rest) = input.strip_prefix('=') {
            if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '\'' | '"')) {
                let rest = &rest[1..];
                let end = rest.find(quote).unwrap_or(rest.len());
                input = rest.get(end + 1..).unwrap_or("");
                return Some((key, &rest[..end]));
            }
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            input = &rest[end..];
            return Some((key, &rest[..end]));
        }
        Some(("", key))
    })
}

fn file_token(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('{')
        && !token.contains('=')
        && token
            .chars()
            .all(|c| c.is_alphanumeric() || "._~@-/\\".contains(c))
        && (token.contains(['/', '\\'])
            || token
                .rsplit_once('.')
                .is_some_and(|(_, ext)| !ext.is_empty()))
}

fn closing_line(line: &str, marker: u8, count: usize) -> bool {
    // mdast slices a fenced block inside a blockquote starting at the opening
    // fence, but includes quote prefixes on subsequent source lines.
    let mut line = line.trim();
    while let Some(rest) = line.strip_prefix('>') {
        line = rest.trim_start();
    }
    line.len() >= count && line.bytes().all(|c| c == marker)
}

/// Physical lines keep their exact terminators for clipboard copies of streamed code.
fn source_lines(mut input: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        if input.is_empty() {
            return None;
        }
        let end = input.find(['\r', '\n']).unwrap_or(input.len());
        let remaining = &input[end..];
        let len = if remaining.starts_with("\r\n") {
            2
        } else {
            usize::from(!remaining.is_empty())
        };
        let line = (&input[..end], &remaining[..len]);
        input = &remaining[len..];
        Some(line)
    })
}

fn make_fence(language: &str, meta: &str, value: &str, source: &str) -> Option<Fence> {
    let first = source_lines(source).next()?.0;
    if first.starts_with("    ") || first.starts_with('\t') {
        return None;
    }
    let first = first.trim_start();
    let marker = first.as_bytes().first().copied()?;
    let count = first.bytes().take_while(|c| *c == marker).count();
    if !matches!(marker, b'`' | b'~') || count < 3 {
        return None;
    }
    let raw_language = language;
    let (language, file) = language
        .split_once(':')
        .filter(|(lang, _)| !lang.is_empty())
        .map_or((language, None), |(lang, file)| {
            (lang, (!file.is_empty()).then_some(file))
        });
    let mut named = None;
    let mut bare = None;
    let mut start = None;
    for (key, value) in attributes(meta) {
        match key {
            "title" | "file" | "filename" | "name" if named.is_none() && !value.is_empty() => {
                named = Some(value)
            }
            "startLine" if start.is_none() => start = value.parse::<u64>().ok(),
            "" if bare.is_none() && file_token(value) => bare = Some(value),
            _ => {}
        }
    }
    // A fence-shaped line can itself be code (inside a larger fence,
    // a quoted example, or preceded by four spaces). The AST value counts
    // only real content lines, including any intentional trailing blank lines.
    let body: Cow<'_, str> = if value.contains('\r') {
        Cow::Owned(value.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(value)
    };
    let lines = body.split('\n').count();
    let mut last = None;
    let mut previous = None;
    let mut source_count = 0;
    for line in source_lines(source).skip(1) {
        previous = last;
        last = Some(line);
        source_count += 1;
    }
    let complete = last.is_some_and(|(line, _)| closing_line(line, marker, count))
        && (source_count > lines || (source_count == 1 && value.is_empty()));
    let last_body = if complete { previous } else { last };
    let mut copied = value.to_owned();
    if let Some((_, ending)) = last_body {
        copied.push_str(ending);
    }
    // CRLF is a physical line ending. A bare carriage return in a command is
    // a terminal control even though the display also wraps it onto a new line.
    let command = crate::ui::terminal::reply::Command::from_block(raw_language, value);
    let visible: SharedString = body.into_owned().into();
    let preview = (complete && lines > COLLAPSE_AT).then(|| {
        CodeBody::new(
            visible
                .split('\n')
                .take(PREVIEW_LINES)
                .collect::<Vec<_>>()
                .join("\n")
                .into(),
            PREVIEW_LINES,
        )
    });
    Some(Fence {
        language: language.to_owned().into(),
        command,
        file: file.or(named).or(bare).map(|s| s.to_owned().into()),
        start_line: start.unwrap_or(1),
        complete,
        source: copied.into(),
        full: CodeBody::new(visible, lines),
        preview,
    })
}

pub(super) fn parse(
    node: &markdown_ast::Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    let markdown_ast::Node::Code(code) = node else {
        return None;
    };
    let source = cx.node_source(node)?;
    let fence = make_fence(
        code.lang.as_deref().unwrap_or(""),
        code.meta.as_deref().unwrap_or(""),
        &code.value,
        source,
    )?;
    let text = fence.source.clone();
    Some(
        MarkdownNode::new(NAME, fence)
            .text(text)
            .markdown(source.to_owned()),
    )
}

struct Options {
    expanded: bool,
    wrap: bool,
}

impl Options {
    fn on_first_display(live: bool) -> Self {
        Self {
            expanded: live,
            wrap: false,
        }
    }

    fn body<'a>(&self, fence: &'a Fence) -> &'a CodeBody {
        if !self.expanded
            && let Some(preview) = &fence.preview
        {
            preview
        } else {
            &fence.full
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Placement<'a> {
    Document,
    Reply(&'a commands::Origin),
    ToolSection,
}

impl Placement<'_> {
    fn in_tool(self) -> bool {
        matches!(self, Self::ToolSection)
    }
}

pub(super) fn render(
    node: &MarkdownNode,
    size: TextSize,
    live: bool,
    placement: Placement<'_>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
    let Some(fence) = node.data::<Fence>() else {
        return div().child(node.as_text().to_owned()).into_any_element();
    };
    let key = format!(
        "md-code-{}",
        node.source_range().map_or(0, |range| range.start)
    );
    if let (Placement::Reply(origin), Some(command)) = (placement, &fence.command) {
        return commands::bar(&key, fence, command, origin, size, window, cx);
    }
    if fence.complete
        && let Some(frame) = diagram::frame(&key, fence, size, placement, window, cx)
    {
        return frame;
    }
    let options =
        window.use_keyed_state(SharedString::from(format!("{key}-options")), cx, |_, _| {
            Options::on_first_display(live)
        });
    let wrap = options.read(cx).wrap;
    let body = options.read(cx).body(fence);
    let collapsed = body.lines < fence.full.lines;
    let section = placement.in_tool();
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    frame_surface(placement, cx)
        .when(!section, |frame| {
            frame.child(code_header(&key, fence, &options, window, cx))
        })
        .child(code_body(
            &key,
            fence,
            body,
            Gutter::numbered(placement, wrap),
            size,
            window,
            cx,
        ))
        .when(fence.preview.is_some(), |frame| {
            let label = if collapsed {
                format!("显示其余 {} 行", fence.full.lines - PREVIEW_LINES)
            } else {
                "收起".into()
            };
            let toggle = Button::new(SharedString::from(format!("{key}-more")))
                .focus_ring(false)
                .ghost()
                .small()
                .text_color(muted)
                .label(label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    options.update(cx, |opt, cx| {
                        opt.expanded = !opt.expanded;
                        cx.notify();
                    });
                });
            if section {
                frame.child(
                    div().flex().mt(px(2.)).child(
                        toggle
                            .compact()
                            .p_0()
                            .h(px(20.))
                            .rounded(px(4.))
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .font_weight(FontWeight::MEDIUM),
                    ),
                )
            } else {
                frame.child(
                    toggle
                        .w_full()
                        .h(px(30.))
                        .rounded_none()
                        .border_t_1()
                        .border_color(border)
                        .text_size(px(12.)),
                )
            }
        })
        .into_any_element()
}

fn frame_surface(placement: Placement<'_>, cx: &gpui_kit::App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .not_italic()
        .overflow_hidden()
        .when(!placement.in_tool(), |frame| {
            frame
                .rounded(crate::ui::tokens::RADIUS_LG)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .shadow(palette::card_shadow(cx))
        })
}

fn code_header(
    key: &str,
    fence: &Fence,
    options: &Entity<Options>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let border = theme.border;
    let mono = theme.mono_font_family.clone();
    let wrap_options = options.clone();
    let wrap = options.read(cx).wrap;
    let mut header = div()
        .flex()
        .w_full()
        .min_w_0()
        .h(px(34.))
        .items_center()
        .gap(px(8.))
        .pl(px(12.))
        .pr(px(6.))
        .border_b_1()
        .border_color(border)
        .text_color(muted)
        .text_size(crate::ui::tokens::TEXT_CAPTION);
    if let Some(file) = &fence.file {
        let file_path = file.clone();
        let file = file.to_string();
        let start = file.rfind(['/', '\\']).map_or(0, |ix| ix + 1);
        header = header
            .child(
                app_icon(super::changes::file_icon(&file))
                    .size(px(14.))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{key}-filename")))
                    .tooltip(move |_, cx| {
                        cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(file_path.clone()))
                            .into()
                    })
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().min_w_0().truncate().child(file[..start].to_owned()))
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(file[start..].to_owned()),
                    ),
            );
    }
    header
        .when(!fence.language.is_empty(), |bar| {
            bar.child(
                div()
                    .flex_none()
                    .font_family(mono)
                    .font_features(typography::code_features())
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .child(fence.language.clone()),
            )
        })
        .child(div().flex_1())
        .child(
            action(
                format!("{key}-wrap").into(),
                if wrap {
                    "关闭自动换行"
                } else {
                    "自动换行"
                },
                26.,
            )
            .selected(wrap)
            .child(app_icon("icons/hugeicons/text-wrap.svg").size(crate::ui::tokens::ICON_SM))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                wrap_options.update(cx, |opt, cx| {
                    opt.wrap = !opt.wrap;
                    cx.notify();
                });
            }),
        )
        .child(copy_action(
            key,
            "复制代码",
            fence.source.clone(),
            26.,
            window,
            cx,
        ))
}

fn body_markdown(language: &str, text: &str) -> String {
    // A tilde-fenced block can legally have backticks in the language; omit invalid
    // tokens when constructing the highlighting-only inner document.
    let lang = if language
        .chars()
        .all(|c| c.is_alphanumeric() || "+#_-.".contains(c))
    {
        language
    } else {
        ""
    };
    fastvibe_app::presentation::tool_output::fenced_source(text, lang)
}

#[derive(Clone, Copy)]
enum Gutter {
    Numbered { wrap: bool },
    ToolSection,
    Command { transcript: bool },
}

struct CodeInsets {
    marker_x: Pixels,
    marker_width: Pixels,
    left: Pixels,
    right: Pixels,
    vertical: Pixels,
}

impl Gutter {
    fn numbered(placement: Placement<'_>, wrap: bool) -> Self {
        if placement.in_tool() {
            Self::ToolSection
        } else {
            Self::Numbered { wrap }
        }
    }

    fn typography(self, size: TextSize) -> (Pixels, Pixels) {
        if matches!(self, Self::ToolSection) {
            (px(12.), px(20.))
        } else {
            let font = code_size(size);
            (font, font * 1.7)
        }
    }

    fn insets(self, digits: usize, ch: Pixels) -> CodeInsets {
        let gutter = px(18.).max(ch * digits as f32);
        let (marker_x, marker_width, left, right, vertical) = match self {
            Self::Numbered { .. } => (px(14.), gutter, px(28.) + gutter, px(14.), px(10.)),
            Self::ToolSection => (px(0.), gutter, px(14.) + gutter, px(0.), px(0.)),
            Self::Command { transcript } => (
                px(14.),
                ch,
                if transcript { px(14.) } else { px(24.) + ch },
                px(0.),
                px(3.),
            ),
        };
        CodeInsets {
            marker_x,
            marker_width,
            left,
            right,
            vertical,
        }
    }
}

fn code_body(
    key: &str,
    fence: &Fence,
    body: &CodeBody,
    mode: Gutter,
    size: TextSize,
    window: &mut Window,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    let wrap = matches!(
        mode,
        Gutter::Numbered { wrap: true } | Gutter::Command { .. }
    );
    let (font_size, line_height) = mode.typography(size);
    let mono = cx.theme().mono_font_family.clone();
    let mut run = window.text_style().to_run(body.text.len());
    run.font = font(mono.clone());
    run.font.features = typography::code_features();
    run.color = cx.theme().muted_foreground;
    let lines = body.lines;
    let digits = fence
        .start_line
        .saturating_add(fence.full.lines as u64 - 1)
        .to_string()
        .len();
    let ch = window
        .text_system()
        .shape_line(
            "0".into(),
            font_size,
            &[TextRun {
                len: 1,
                ..run.clone()
            }],
            None,
        )
        .width;
    let CodeInsets {
        marker_x,
        marker_width,
        left,
        right,
        vertical,
    } = mode.insets(digits, ch);
    let min_width = if wrap {
        px(0.)
    } else {
        body.width(&mono, font_size, &run, window) + left + right + px(1.)
    };
    let start = fence.start_line;
    let numbers_text = body.text.clone();
    let numbers = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let layouts = if wrap {
                window
                    .text_system()
                    .shape_text(
                        numbers_text.clone(),
                        font_size,
                        std::slice::from_ref(&run),
                        Some((bounds.size.width - left - right).max(px(1.))),
                        None,
                    )
                    .ok()
            } else {
                None
            };
            let clip = window.content_mask().bounds;
            let mut origin = bounds.origin + point(marker_x, px(0.));
            for i in 0..lines {
                let height = layouts
                    .as_ref()
                    .and_then(|rows| rows.get(i))
                    .map_or(1, |row| row.wrap_boundaries.len() + 1);
                if origin.y + line_height < clip.top() {
                    origin.y += line_height * height as f32;
                    continue;
                }
                if origin.y >= clip.bottom() {
                    break;
                }
                let label: SharedString = match mode {
                    Gutter::Numbered { .. } | Gutter::ToolSection => {
                        start.saturating_add(i as u64).to_string().into()
                    }
                    Gutter::Command { .. } => "$".into(),
                };
                let mut label_run = run.clone();
                label_run.len = label.len();
                let number = window
                    .text_system()
                    .shape_line(label, font_size, &[label_run], None);
                let _ = number.paint(
                    origin,
                    line_height,
                    TextAlign::Right,
                    Some(marker_width),
                    window,
                    cx,
                );
                origin.y += line_height * height as f32;
            }
        },
    )
    .absolute()
    .size_full();
    let code = StyleRefinement::default()
        .p_0()
        .border_0()
        .rounded_none()
        .bg(Hsla::transparent_black())
        .font_family(mono)
        .font_features(typography::code_features())
        .text_size(font_size)
        .line_height(line_height);
    let code = if wrap {
        code.whitespace_normal()
    } else {
        code.whitespace_nowrap()
    };
    let inner = TextView::markdown(
        SharedString::from(format!("{key}-body")),
        body.markdown
            .get_or_init(|| body_markdown(&fence.language, &body.text).into())
            .clone(),
    )
    .style(markdown_style(Prose::Reply(size), cx.theme()).with_code_block(code))
    .code_block_actions(|_, _, _| gpui_kit::Empty)
    .selectable(true)
    .text_size(font_size)
    .line_height(line_height);
    div()
        .id(SharedString::from(format!("{key}-scroll")))
        .w_full()
        .min_w_0()
        .py(vertical)
        .when(!wrap, |body| body.overflow_x_scroll())
        .child(
            div()
                .relative()
                .min_w_full()
                .when(!wrap, |body| body.w(min_width))
                .min_h(line_height * lines as f32)
                .when(!matches!(mode, Gutter::Command { transcript: true }), |e| {
                    e.child(numbers)
                })
                .child(div().pl(left).pr(right).w_full().min_w_0().child(inner)),
        )
}

#[cfg(test)]
mod tests {
    use super::{Options, body_markdown, make_fence, source_lines};

    #[test]
    fn file_read_sections_keep_source_line_numbers_and_share_the_card_gutter() {
        use super::{Fence, Gutter, Placement, Prose, TextSize, px};
        use fastvibe_app::presentation::tool_output::ResultFormat;
        use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
        let numbered = (999..1020)
            .map(|i| format!("{i}\t  行 {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let result = ResultFormat::File(Some("demo.rs")).present(&numbered);
        let source = super::super::source(&result.markdown, false, false);
        let extensions = super::super::extensions(&source, false, Prose::ToolResult);
        let nodes = parse_markdown(&source, extensions.into()).unwrap();
        let [BlockNode::Custom { node, .. }] = nodes.as_slice() else {
            panic!("expected a file excerpt")
        };
        let fence = node.data::<Fence>().unwrap();
        assert_eq!(fence.start_line, 999);
        assert_eq!(fence.full.text.as_ref(), result.copy);
        assert_eq!(fence.preview.as_ref().unwrap().lines, 7);

        for size in TextSize::ALL {
            let mode = Gutter::numbered(Placement::ToolSection, false);
            assert_eq!(mode.typography(size), (px(12.), px(20.)));
            let digits = (fence.start_line + fence.full.lines as u64 - 1)
                .to_string()
                .len();
            let inset = mode.insets(digits, px(7.));
            assert_eq!(inset.marker_x, px(0.));
            assert_eq!(inset.marker_width, px(7.) * 4.);
            assert_eq!(inset.left, px(14.) + inset.marker_width);
            assert_eq!((inset.right, inset.vertical), (px(0.), px(0.)));
        }
    }

    #[test]
    fn command_bars_use_the_original_language_and_a_real_closing_fence() {
        let source = "~~~console\r\n$ pwd\r\n/project\r\n~~~";
        let closed = make_fence("console", "", "$ pwd\r\n/project", source).unwrap();
        assert!(closed.complete);
        assert_eq!(closed.full.text.as_ref(), "$ pwd\n/project");
        let command = closed.command.unwrap();
        assert_eq!(command.text.as_ref(), "pwd");
        assert!(command.runnable());
        let open = make_fence("sh", "", "pwd", "```sh\npwd").unwrap();
        assert!(open.command.is_some() && !open.complete);
        let file = make_fence("sh:setup.sh", "", "pwd", "```sh:setup.sh\npwd\n```").unwrap();
        assert!(file.complete && file.command.is_none());
        let control = make_fence("sh", "", "pwd\rdate", "~~~sh\npwd\rdate\n~~~").unwrap();
        assert!(!control.command.unwrap().runnable());
    }

    #[test]
    fn collapsed_and_streaming_code_copy_the_entire_original_payload() {
        let value = (1..=21)
            .map(|i| format!("  line {i}"))
            .collect::<Vec<_>>()
            .join("\r\n");
        let source = format!("```rust:start.rs startLine=24\r\n{value}\r\n```");
        let block = make_fence("rust:start.rs", "startLine=24", &value, &source).unwrap();
        assert_eq!(block.language.as_ref(), "rust");
        assert_eq!(block.file.as_deref(), Some("start.rs"));
        assert_eq!(block.start_line, 24);
        assert_eq!(block.full.lines, 21);
        let preview = block.preview.as_ref().unwrap();
        assert_eq!(preview.lines, 7);
        assert!(preview.text.ends_with("line 7"));
        assert_eq!(block.source.as_ref(), format!("{value}\r\n"));
        let streaming = make_fence("rust", "", &value, &format!("```rust\r\n{value}")).unwrap();
        assert!(streaming.preview.is_none());
        assert_eq!(streaming.source.as_ref(), value);
        let mut live = Options::on_first_display(true);
        assert_eq!(live.body(&streaming).lines, 21);
        assert_eq!(live.body(&block).lines, 21);
        live.expanded = false;
        assert_eq!(live.body(&block).lines, 7);
        let mut reopened = Options::on_first_display(false);
        assert_eq!(reopened.body(&block).lines, 7);
        reopened.expanded = true;
        assert_eq!(reopened.body(&block).lines, 21);
    }

    #[test]
    fn copy_keeps_blank_lines_indentation_literals_and_the_original_terminator() {
        let cases = [
            (
                "~~~\r\n>   body\r\n>   \r\n>   ~~~",
                "body\r\n",
                "body\r\n\r\n",
            ),
            ("```\nx\n", "x", "x\n"),
            ("```\nx\n\n", "x\n", "x\n\n"),
            ("```\n\n```", "", "\n"),
            ("```\n```", "", ""),
            ("````\nx\n  ```", "x\n  ```", "x\n  ```"),
            ("```\nx\n> ```", "x\n> ```", "x\n> ```"),
            ("```\n    ```", "    ```", "    ```"),
            ("```\r\t正文\r```", "\t正文", "\t正文\r"),
        ];
        for (raw, value, expected) in cases {
            assert_eq!(
                make_fence("", "", value, raw).unwrap().source.as_ref(),
                expected,
                "{raw:?}"
            );
        }
        assert!(make_fence("", "", "```", "    ```").is_none());
        assert_eq!(
            source_lines("a\rb\r\nc\n").collect::<Vec<_>>(),
            [("a", "\r"), ("b", "\r\n"), ("c", "\n")]
        );
    }

    #[test]
    fn fence_metadata_handles_quoted_names_and_path_priority_without_opening_paths() {
        for (lang, meta, name, start) in [
            (
                "py:path/to/demo.py",
                "title=ignored.py",
                Some("path/to/demo.py"),
                1,
            ),
            (
                "rust",
                "docs/a.rs filename='files/my file.rs' startLine=80",
                Some("files/my file.rs"),
                80,
            ),
            ("js", "{1} src\\demo.js", Some("src\\demo.js"), 1),
            (
                "ts",
                "title=\"demo file.ts\" startLine=nonnumeric",
                Some("demo file.ts"),
                1,
            ),
            ("rust", "{1,2} hello run=true", None, 1),
        ] {
            let block = make_fence(lang, meta, "x", "```\nx\n```").unwrap();
            assert_eq!(block.file.as_deref(), name);
            assert_eq!(block.start_line, start);
        }
    }

    #[test]
    fn code_fences_in_the_displayed_source_cannot_escape_the_highlight_view() {
        use pulldown_cmark::{Event, Parser, Tag};
        let raw = "  <b>代码</b>\n````\n# literal markdown";
        let display = body_markdown("rust", raw);
        let mut code_blocks = 0;
        let mut parsed = String::new();
        for event in Parser::new(&display) {
            match event {
                Event::Start(Tag::CodeBlock(_)) => code_blocks += 1,
                Event::Text(text) => parsed.push_str(&text),
                _ => {}
            }
        }
        assert_eq!(code_blocks, 1);
        assert_eq!(parsed, format!("{raw}\n"));
    }
}
