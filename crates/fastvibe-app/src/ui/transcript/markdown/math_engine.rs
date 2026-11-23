use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_parser::parse;
use ratex_svg::{SvgColorSyntax, SvgOptions, render_to_svg_with_color_syntax};
use ratex_types::{color::Color, math_style::MathStyle};
use std::ops::Range;

#[derive(Debug)]
pub(super) struct Picture {
    pub svg: Vec<u8>,
    pub width: f32,
    pub ascent: f32,
    pub depth: f32,
}

#[derive(Clone, Debug)]
pub(super) struct FormulaError {
    pub message: String,
    pub range: Option<Range<usize>>,
}

impl FormulaError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            range: None,
        }
    }
}

fn check_input(tex: &str) -> Result<(), FormulaError> {
    if tex.len() > 8192 {
        return Err(FormulaError::new("公式超过 8 KiB"));
    }
    let mut chars = tex.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch != '\\' {
            continue;
        }
        let Some(&(_, first)) = chars.peek() else {
            break;
        };
        if !first.is_ascii_alphabetic() {
            chars.next();
            continue;
        }
        while chars.peek().is_some_and(|(_, c)| c.is_ascii_alphabetic()) {
            chars.next();
        }
        let end = chars.peek().map_or(tex.len(), |(i, _)| *i);
        let command = &tex[start + 1..end];
        if matches!(
            command,
            "includegraphics"
                | "href"
                | "url"
                | "input"
                | "include"
                | "htmlStyle"
                | "htmlId"
                | "htmlClass"
                | "htmlData"
                | "html@mathml"
        ) {
            return Err(FormulaError {
                message: format!("公式中不支持命令 \\{command}"),
                range: Some(start..end),
            });
        }
    }
    Ok(())
}

// The renderer consumes only our typesetter's primitive geometry. Reject even
// locally generated image references, fallback text/font lookups and styles.
fn verify_outlines(svg: &str) -> Result<(), FormulaError> {
    if svg.len() > 2 * 1024 * 1024 {
        return Err(FormulaError::new("公式图形过大"));
    }
    let doc = roxmltree::Document::parse_with_options(
        svg,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .map_err(|_| FormulaError::new("无法读取公式轮廓"))?;
    for node in doc.descendants().filter(|node| node.is_element()) {
        if !matches!(node.tag_name().name(), "svg" | "path" | "rect" | "line")
            || node.attributes().any(|attr| {
                !matches!(
                    attr.name(),
                    "viewBox"
                        | "width"
                        | "height"
                        | "d"
                        | "x"
                        | "y"
                        | "x1"
                        | "y1"
                        | "x2"
                        | "y2"
                        | "stroke"
                        | "fill"
                        | "stroke-opacity"
                        | "fill-opacity"
                        | "fill-rule"
                        | "stroke-width"
                        | "stroke-linecap"
                        | "stroke-linejoin"
                        | "stroke-dasharray"
                ) || attr.value().contains("url(")
            })
        {
            return Err(FormulaError::new("公式包含无法显示的字形或资源"));
        }
    }
    Ok(())
}

pub(super) fn typeset(tex: &str, display: bool, ink: [u8; 4]) -> Result<Picture, FormulaError> {
    check_input(tex)?;
    let ast = parse(tex).map_err(|e| FormulaError {
        message: e.message,
        range: e.loc.map(|loc| loc.start..loc.end),
    })?;
    let [r, g, b, a] = ink.map(|n| f32::from(n) / 255.);
    let layout = layout(
        &ast,
        &LayoutOptions::default()
            .with_style(if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            })
            .with_color(Color::new(r, g, b, a)),
    );
    validate_layout(&layout).map_err(FormulaError::new)?;
    let (width, height) = (layout.width, layout.height + layout.depth);
    if !(0.001..=256.).contains(&width) || !(0.001..=80.).contains(&height) {
        return Err(FormulaError::new("公式尺寸超出显示范围"));
    }
    let list = to_display_list(&layout);
    if list.items.len() > 2048 {
        return Err(FormulaError::new("公式绘制项过多"));
    }
    // RaTeX expresses intrinsic SVG dimensions in points (4/3 CSS pixels).
    // Use retina resolution for normal text and bound allocations for wide arrays.
    let scale = 48_f64
        .min(3072. / width.max(height))
        .min((4_000_000. / (width * height)).sqrt());
    let svg = render_to_svg_with_color_syntax(
        &list,
        &SvgOptions {
            font_size: scale * 0.75,
            padding: 0.,
            stroke_width: scale / 24.,
            embed_glyphs: true,
            font_dir: String::new(),
        },
        SvgColorSyntax::Rgb,
    );
    verify_outlines(&svg)?;
    Ok(Picture {
        svg: svg.into_bytes(),
        width: width as f32,
        ascent: layout.height as f32,
        depth: layout.depth as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const INK: [u8; 4] = [37, 46, 62, 255];

    #[test]
    fn builds_and_rasterizes_math_outlines_with_baseline_and_color() {
        for source in [
            r"x^2",
            r"\frac{1}{\sqrt{x}}",
            r"\begin{pmatrix}a & b \\ c & d\end{pmatrix}",
            r"\color{red}x+\alpha",
        ] {
            let p = typeset(source, true, INK).unwrap();
            let svg = std::str::from_utf8(&p.svg).unwrap();
            assert!(svg.contains("<path"));
            let tree = resvg::usvg::Tree::from_data(&p.svg, &Default::default()).unwrap();
            let size = tree.size().to_int_size();
            let mut pixels = resvg::tiny_skia::Pixmap::new(size.width(), size.height()).unwrap();
            resvg::render(&tree, Default::default(), &mut pixels.as_mut());
            assert!(pixels.pixels().iter().any(|p| p.alpha() > 0));
        }
        let inline = typeset(r"\sum_{k=1}^n k", false, INK).unwrap();
        let block = typeset(r"\sum_{k=1}^n k", true, INK).unwrap();
        assert!(block.ascent + block.depth > inline.ascent + inline.depth);
        assert!(block.depth > 0.);
        assert!(
            std::str::from_utf8(&block.svg)
                .unwrap()
                .contains("rgb(37,46,62)")
        );
    }

    #[test]
    fn failed_or_resource_bearing_math_is_returned_as_an_error() {
        for tex in [
            r"\frac{x}{",
            r"\input{some/file}",
            r"\href{file:///x}{x}",
            r"\includegraphics{https://example.org/image}",
            r"\htmlStyle{background:red}{x}",
            r"\rule{300em}{100em}",
        ] {
            assert!(typeset(tex, false, INK).is_err(), "{tex}");
        }
        assert!(typeset(&"x".repeat(8193), false, INK).is_err());
        assert!(verify_outlines(r#"<svg><image href="x"/></svg>"#).is_err());
        assert!(verify_outlines(r#"<svg><rect fill="url(https://example.org)"/></svg>"#).is_err());
    }
}
