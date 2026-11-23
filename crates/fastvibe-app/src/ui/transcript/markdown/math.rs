use super::*;
use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    markdown_ast,
};
use std::{ops::Range, sync::OnceLock};

#[path = "math_engine.rs"]
mod engine;

const BLOCK: &str = "transcript-math-block";
const INLINE: &str = "transcript-math-inline";

struct Formula {
    tex: SharedString,
    complete: bool,
    number: OnceLock<Option<usize>>,
}

fn formula_node(name: &'static str, tex: &str, source: &str, complete: bool) -> MarkdownNode {
    let tex = SharedString::from(tex.to_owned());
    MarkdownNode::new(
        name,
        Formula {
            tex: tex.clone(),
            complete,
            number: OnceLock::new(),
        },
    )
    .text(tex)
    .markdown(source.to_owned())
}

// In a blockquote mdast's original source includes the quote prefix on subsequent lines.
fn closed(source: &str) -> bool {
    let mut lines = source.lines();
    let first = lines.next().unwrap_or("").trim_start();
    let Some(marker) = first.as_bytes().first() else {
        return false;
    };
    let count = first.bytes().take_while(|ch| ch == marker).count();
    let mut last = lines.next_back().unwrap_or("").trim();
    while let Some(inner) = last.strip_prefix('>') {
        last = inner.trim_start();
    }
    last.len() >= count && last.bytes().all(|ch| ch == *marker)
}

fn block_value(node: &markdown_ast::Node) -> Option<&str> {
    match node {
        markdown_ast::Node::Math(math) => Some(&math.value),
        markdown_ast::Node::Code(code) if code.lang.as_deref() == Some("math") => Some(&code.value),
        _ => None,
    }
}

struct Inline {
    live: bool,
}

impl MarkdownPlugin for Inline {
    fn name(&self) -> &str {
        INLINE
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::InlineMath(math) = node else {
            return None;
        };
        let source = cx.node_source(node)?;
        // A single $ in replies commonly denotes a price.
        source
            .starts_with("$$")
            .then(|| formula_node(INLINE, &math.value, source, true))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Option<InlineElement> {
        let formula = node.data::<Formula>()?;
        let em = context.font_size() * 1.21;
        let key = format!("md-inline-math-{}", node.source_range()?.start);
        match picture(
            &key,
            formula,
            false,
            self.live,
            context.text_style().color,
            window,
            cx,
        ) {
            Some(Ok(drawing)) => {
                Some(InlineElement::new(drawing.element(em)).with_baseline(em * drawing.ascent))
            }
            Some(Err(error)) => Some(InlineElement::new(fallback(
                &key,
                formula,
                Some(&error),
                context.font_size(),
                cx,
            ))),
            None => None,
        }
    }
}

pub(super) fn extend(registry: MarkdownExtensions, live: bool) -> MarkdownExtensions {
    registry.plugin(Inline { live }).block_parser(|node, cx| {
        let tex = block_value(node)?;
        let source = cx.node_source(node)?;
        Some(formula_node(BLOCK, tex, source, closed(source)))
    })
}

// GPUI Kit parses single-dollar spans before checking plugins. Protect only
// literal delimiters that could swallow a real inline equation between them.
// The target AST keeps code spans, fenced examples and actual TeX untouched.
pub(in crate::ui::transcript) fn prepare(source: String) -> String {
    let Some(double) = source.find("$$") else {
        return source;
    };
    let bytes = source.as_bytes();
    fn solitary(bytes: &[u8], i: usize) -> bool {
        bytes.get(i) == Some(&b'$')
            && i.checked_sub(1).and_then(|j| bytes.get(j)) != Some(&b'$')
            && bytes.get(i + 1) != Some(&b'$')
    }
    // A document with only doubled delimiters takes this allocation-free path.
    let count = bytes
        .iter()
        .enumerate()
        .filter(|(i, b)| **b == b'$' && solitary(bytes, *i))
        .take(2)
        .count();
    if count < 2 || double + 2 == source.len() {
        return source;
    }
    let mut options = math_options();
    options.math_text_single_dollar = false;
    let Ok(root) = ::markdown::to_mdast(&source, &options) else {
        return source;
    };
    let mut edits = Vec::new();
    let mut blocks = vec![&root];
    while let Some(block) = blocks.pop() {
        if !matches!(
            block,
            markdown_ast::Node::Paragraph(_)
                | markdown_ast::Node::Heading(_)
                | markdown_ast::Node::TableCell(_)
        ) {
            if let Some(children) = block.children() {
                blocks.extend(children.iter().rev());
            }
            continue;
        }
        let mut inline = vec![block];
        let mut singles = Vec::new();
        let mut equations = Vec::new();
        while let Some(node) = inline.pop() {
            match node {
                markdown_ast::Node::InlineMath(math) => {
                    if let Some(pos) = &math.position {
                        equations.push(pos.start.offset)
                    }
                }
                markdown_ast::Node::Text(text) => {
                    if let Some(pos) = &text.position {
                        for i in pos.start.offset..pos.end.offset {
                            if solitary(bytes, i)
                                && bytes[..i]
                                    .iter()
                                    .rev()
                                    .take_while(|b| **b == b'\\')
                                    .count()
                                    .is_multiple_of(2)
                            {
                                singles.push(i);
                            }
                        }
                    }
                }
                _ => {
                    if let Some(children) = node.children() {
                        inline.extend(children.iter().rev());
                    }
                }
            }
        }
        for pair in singles.windows(2) {
            let index = equations.partition_point(|pos| *pos < pair[0]);
            if equations.get(index).is_some_and(|pos| *pos < pair[1]) {
                edits.extend_from_slice(pair);
            }
        }
    }
    if edits.is_empty() {
        return source;
    }
    edits.sort_unstable();
    edits.dedup();
    let mut protected = String::with_capacity(source.len() + edits.len());
    let mut start = 0;
    for i in edits {
        protected.push_str(&source[start..i]);
        protected.push('\\');
        start = i;
    }
    protected.push_str(&source[start..]);
    protected
}

fn math_options() -> ::markdown::ParseOptions {
    let mut options = ::markdown::ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    options
}

fn block_offsets(source: &str) -> Vec<usize> {
    // Use the same AST as TextView for nested lists, quoted blocks and code examples.
    let Ok(root) = ::markdown::to_mdast(source, &math_options()) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    let mut stack = vec![&root];
    while let Some(node) = stack.pop() {
        if block_value(node).is_some() {
            if let Some(pos) = node.position() {
                blocks.push(pos.start.offset);
            }
        } else if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
    blocks
}

pub(super) fn numbered_blocks(
    registry: MarkdownExtensions,
    source: &SharedString,
    live: bool,
    size: TextSize,
) -> MarkdownExtensions {
    if !(source.contains("$$") || source.contains("math")) {
        return registry;
    }
    let source = source.clone();
    let indices = OnceLock::new();
    registry.block_renderer(BLOCK, move |node, window, cx| {
        let Some(formula) = node.data::<Formula>() else {
            return div().child(node.as_text().to_owned()).into_any_element();
        };
        let range = node.source_range().unwrap_or(0..0);
        let number = *formula.number.get_or_init(|| {
            indices
                .get_or_init(|| block_offsets(&source))
                .binary_search(&range.start)
                .ok()
                .map(|n| n + 1)
        });
        render_block(
            range.start,
            number,
            formula,
            live,
            px(size.prose()),
            window,
            cx,
        )
    })
}

struct Drawing {
    image: Arc<Image>,
    width: f32,
    ascent: f32,
    depth: f32,
}

impl Drawing {
    fn element(&self, em: Pixels) -> impl IntoElement {
        img(self.image.clone())
            .flex_none()
            .w(em * self.width)
            .h(em * (self.ascent + self.depth))
    }
}

type DrawingResult = Result<Arc<Drawing>, engine::FormulaError>;

#[derive(Default)]
struct Typesetting {
    request: Option<(SharedString, [u8; 4])>,
    drawing: Option<Arc<Drawing>>,
    error: Option<engine::FormulaError>,
    task: Option<Task<()>>,
}

impl Typesetting {
    fn clear_picture(&mut self, cx: &mut gpui_kit::App) {
        if let Some(old) = self.drawing.take() {
            old.image.clone().remove_asset(cx);
        }
    }

    fn visible(&self, live: bool) -> Option<DrawingResult> {
        if !live && let Some(error) = &self.error {
            return Some(Err(error.clone()));
        }
        self.drawing.clone().map(Ok)
    }
}

// A keyed job belongs to this displayed formula. Scrolling away, replacing a
// message or changing theme drops its old job/image; a slow result cannot replace
// a newer expression. Parsing and font outline extraction run off the UI thread.
fn picture(
    key: &str,
    formula: &Formula,
    display: bool,
    live: bool,
    color: Hsla,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Option<DrawingResult> {
    let state =
        window.use_keyed_state(SharedString::from(format!("{key}-drawing")), cx, |_, cx| {
            cx.on_release(|this: &mut Typesetting, cx| this.clear_picture(cx))
                .detach();
            Typesetting::default()
        });
    let color = Rgba::from(color);
    let ink = [color.r, color.g, color.b, color.a].map(|v| (v * 255.).round() as u8);
    let request = (formula.tex.clone(), ink);
    if state.read(cx).request.as_ref() != Some(&request) {
        state.update(cx, |state, cx| {
            if !live
                || state
                    .request
                    .as_ref()
                    .is_none_or(|(_, old_ink)| *old_ink != ink)
            {
                state.clear_picture(cx);
            }
            state.error = None;
            state.request = Some(request.clone());
            let source = request.0.clone();
            let job = cx.background_spawn(async move { engine::typeset(&source, display, ink) });
            state.task = Some(cx.spawn(async move |weak, cx| {
                let result = job.await;
                let _ = weak.update(cx, |state, cx| {
                    if state.request.as_ref() == Some(&request) {
                        match result {
                            Ok(p) => {
                                state.clear_picture(cx);
                                state.drawing = Some(Arc::new(Drawing {
                                    image: Arc::new(Image::from_bytes(ImageFormat::Svg, p.svg)),
                                    width: p.width,
                                    ascent: p.ascent,
                                    depth: p.depth,
                                }));
                            }
                            Err(error) => state.error = Some(error),
                        }
                        cx.notify();
                    }
                });
            }));
        });
    }
    state.read(cx).visible(live)
}

fn highlight_range(tex: &str, error: &engine::FormulaError) -> Option<Range<usize>> {
    if tex.is_empty() {
        return None;
    }
    let range = error.range.clone().unwrap_or(0..tex.len());
    let start = tex.floor_char_boundary(range.start.min(tex.len() - 1));
    let end = tex.ceil_char_boundary(range.end.clamp(start + 1, tex.len()));
    Some(start..end)
}

fn fallback(
    key: &str,
    formula: &Formula,
    error: Option<&engine::FormulaError>,
    prose_size: Pixels,
    cx: &gpui_kit::App,
) -> AnyElement {
    let theme = cx.theme();
    let text = StyledText::new(formula.tex.clone());
    let mut row = div()
        .id(SharedString::from(format!("{key}-source")))
        .min_w_0()
        .font_family(theme.mono_font_family.clone())
        .text_size(prose_size * (13. / 15.));
    if let Some(error) = error {
        let hint = SharedString::from(error.message.clone());
        row = row.tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx));
        if let Some(range) = highlight_range(&formula.tex, error) {
            return row
                .child(text.with_highlights([(
                    range,
                    HighlightStyle {
                        color: Some(theme.danger),
                        background_color: Some(theme.danger.opacity(0.12)),
                        ..Default::default()
                    },
                )]))
                .into_any_element();
        }
    }
    row.child(text).into_any_element()
}

fn render_block(
    offset: usize,
    number: Option<usize>,
    formula: &Formula,
    live: bool,
    prose_size: Pixels,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
    let key = format!("md-display-math-{offset}");
    let ink = cx.theme().foreground;
    let result = formula
        .complete
        .then(|| picture(&key, formula, true, live, ink, window, cx))
        .flatten();
    let width = result
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map_or(px(0.), |drawing| {
            (prose_size * 1.27) * drawing.width + px(104.)
        });
    let content = match result {
        Some(Ok(drawing)) => drawing.element(prose_size * 1.27).into_any_element(),
        Some(Err(error)) => fallback(&key, formula, Some(&error), prose_size, cx),
        None => fallback(&key, formula, None, prose_size, cx),
    };
    let group: SharedString = key.clone().into();
    let focus = window.use_keyed_state(SharedString::from(format!("{key}-focus")), cx, |_, cx| {
        cx.focus_handle()
    });
    let focus = focus.read(cx).clone();
    let copy =
        copy_action(&key, "复制 LaTeX", formula.tex.clone(), 28., window, cx).track_focus(&focus);
    let show_copy = focus.is_focused(window);
    div()
        .id(group.clone())
        .group(group.clone())
        .relative()
        .w_full()
        .min_w_0()
        .rounded(crate::ui::tokens::RADIUS_LG)
        .bg(cx.theme().secondary)
        .flex()
        .items_center()
        .child(
            div()
                .id(SharedString::from(format!("{key}-scroll")))
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .child(
                    div()
                        .flex()
                        .min_w_full()
                        .w(width)
                        .px(px(52.))
                        .py(px(17.))
                        .justify_center()
                        .child(content),
                ),
        )
        .when_some(number, |row, n| {
            row.child(
                div()
                    .absolute()
                    .right(px(14.))
                    .text_size(px(13.))
                    .text_color(cx.theme().muted_foreground)
                    .opacity(if show_copy { 0. } else { 1. })
                    .group_hover(group.clone(), |s| s.opacity(0.))
                    .child(format!("({n})")),
            )
        })
        .child(
            div()
                .absolute()
                .top(px(4.))
                .right(px(4.))
                .opacity(if show_copy { 1. } else { 0. })
                .group_hover(group, |s| s.opacity(1.))
                .child(copy),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{block_offsets, closed, engine, highlight_range, prepare};

    #[test]
    fn a_stream_keeps_the_previous_formula_until_a_replacement_typesets() {
        let mut state = super::Typesetting {
            error: Some(engine::FormulaError {
                message: "incomplete".into(),
                range: None,
            }),
            ..Default::default()
        };
        assert!(state.visible(true).is_none());
        state.drawing = Some(std::sync::Arc::new(super::Drawing {
            image: std::sync::Arc::new(super::Image::empty()),
            width: 1.,
            ascent: 1.,
            depth: 0.,
        }));
        assert!(matches!(state.visible(true), Some(Ok(_))));
        assert!(matches!(state.visible(false), Some(Err(_))));
    }

    #[test]
    fn numbers_only_display_equations_in_document_order() {
        let source = "Text $$x^2$$ and $5 or $10.\n\n````md\n```math\nx\n```\n````\n\n> $$\n> y\n> $$\n\n```math\nz\n```";
        assert_eq!(
            block_offsets(source),
            [
                source.find("> $$").unwrap() + 2,
                source.rfind("```math").unwrap()
            ]
        );
    }

    #[test]
    fn waits_for_the_matching_closing_fence_before_typesetting() {
        for source in ["$$\nx", "$$\nx\n", "````math\nx\n```", "$$"] {
            assert!(!closed(source), "{source}")
        }
        for source in ["$$\nx\n$$", "$$\n> x\n> $$", "~~~math\nx\n~~~~"] {
            assert!(closed(source), "{source}")
        }
    }

    #[test]
    fn protects_equations_between_prices_without_editing_code_or_tex() {
        let source = r"Pay $5 for $$x^2$$ or $10 for `$5 $$a$$ $10`.";
        assert_eq!(
            prepare(source.to_owned()),
            r"Pay \$5 for $$x^2$$ or \$10 for `$5 $$a$$ $10`."
        );
        for s in [
            r"Pay $5 or $10.",
            r"Use `$5 $$a$$ $10`.",
            r"$5 / $10. Then $$x^2$$.",
            r"Escaped \$2 $$x^2$$ costs \$3.",
        ] {
            assert_eq!(prepare(s.to_owned()), s);
        }
    }

    #[test]
    fn preserves_utf8_boundaries_in_error_highlights() {
        let error = engine::FormulaError {
            message: "bad".into(),
            range: Some(2..2),
        };
        assert_eq!(highlight_range("a界b", &error), Some(1..4));
    }
}
