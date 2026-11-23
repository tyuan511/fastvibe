use crate::ui::transcript::markdown::svg::fragment as svg_fragment;
use anyhow::{Context as _, Result, bail, ensure};
use merman::{
    MermaidEngine, OperationControl, RenderOutput, RenderRequest, Renderer,
    SourcePresentationConfig, SvgRequest,
};
use resvg::{
    tiny_skia,
    usvg::{self, roxmltree},
};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

const MAX_MERMAID_BYTES: usize = 64 * 1024;
const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;
const MAX_SOURCE_EDGE: f32 = 32_768.;
const MAX_PREVIEW_EDGE: f32 = 2048.;
const MAX_EMBEDDED_PIXELS: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Svg,
    Mermaid,
}

impl Kind {
    pub(super) fn detect(lang: &str) -> Option<Self> {
        match lang {
            "svg" => Some(Self::Svg),
            "mermaid" => Some(Self::Mermaid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Colors {
    pub(super) surface: u32,
    pub(super) subtle: u32,
    pub(super) border: u32,
    pub(super) foreground: u32,
    pub(super) line: u32,
}

pub(super) struct Raster {
    pub(super) png: Vec<u8>,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) title: Option<String>,
}

fn mermaid(source: &str, colors: Colors) -> Result<String> {
    ensure!(source.len() <= MAX_MERMAID_BYTES, "Mermaid 源码超过 64 KiB");
    let color = |value| format!("#{value:06x}");
    let site = SourcePresentationConfig::from_value(serde_json::json!({
        "theme":"base", "securityLevel":"strict", "htmlLabels":false, "fontFamily":"Inter, sans-serif",
        "flowchart":{"htmlLabels":false,"padding":8},
        "themeVariables":{
            "background":color(colors.surface), "mainBkg":color(colors.surface), "primaryColor":color(colors.surface),
            "secondaryColor":color(colors.subtle), "tertiaryColor":color(colors.subtle),
            "clusterBkg":color(colors.subtle), "clusterBorder":color(colors.border), "nodeBorder":color(colors.border),
            "primaryBorderColor":color(colors.border), "secondaryBorderColor":color(colors.border), "tertiaryBorderColor":color(colors.border),
            "primaryTextColor":color(colors.foreground), "secondaryTextColor":color(colors.foreground),
            "tertiaryTextColor":color(colors.foreground), "textColor":color(colors.foreground), "titleColor":color(colors.foreground),
            "edgeLabelBackground":color(colors.surface), "lineColor":color(colors.line), "fontSize":"12px", "fontFamily":"Inter, sans-serif"
        }
    }));
    let renderer = Renderer::new()
        .with_presentation_engine(MermaidEngine::new().with_site_config(site))
        .with_parse_options(merman::ParseOptions::strict());
    let request = SvgRequest {
        environment: merman::SvgEnvironment::deterministic()
            .with_resource_policy(merman::svg::RenderResourcePolicy::interactive()),
        ..Default::default()
    };
    match renderer.render(RenderRequest::svg(
        source,
        OperationControl::new().with_deadline(Duration::from_secs(4)),
        request,
    ))? {
        RenderOutput::Svg(Some(svg)) => Ok(svg.svg().to_owned()),
        _ => bail!("未找到可渲染的 Mermaid 图表"),
    }
}

// These are host fonts. No diagram-provided string is ever used as a filesystem path.
fn parse_xml(source: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 32_768,
            ..Default::default()
        },
    )
    .context("SVG XML 格式无效")
}

fn validate_css(value: &str) -> Result<()> {
    let text = value.to_ascii_lowercase();
    ensure!(
        !text.contains("@import") && !text.contains("@font-face"),
        "SVG 含有外部样式或字体引用"
    );
    for tail in text.split("url(").skip(1) {
        let (target, _) = tail.split_once(')').context("SVG 样式中的 url() 不完整")?;
        ensure!(
            target.trim().trim_matches(['\'', '"']).starts_with('#'),
            "SVG 样式引用了外部资源"
        );
    }
    Ok(())
}

fn validate(doc: &roxmltree::Document<'_>) -> Result<Option<String>> {
    let root = doc.root_element();
    ensure!(root.tag_name().name() == "svg", "未找到 SVG 根元素");
    ensure!(
        root.tag_name()
            .namespace()
            .is_none_or(|ns| ns == "http://www.w3.org/2000/svg"),
        "SVG 根元素的命名空间无效"
    );
    for node in root.descendants().filter(|n| n.is_element()) {
        ensure!(
            node.ancestors().take(130).count() <= 128,
            "SVG 元素嵌套超过 128 层"
        );
        let tag = node.tag_name().name();
        ensure!(
            !matches!(
                tag,
                "script"
                    | "foreignObject"
                    | "iframe"
                    | "animate"
                    | "animateTransform"
                    | "animateMotion"
                    | "set"
            ),
            "原生静态预览不支持 <{tag}>"
        );
        if tag == "style" {
            validate_css(node.text().unwrap_or_default())?;
        }
        for attr in node.attributes() {
            let (name, value) = (attr.name(), attr.value().trim());
            ensure!(
                !name.to_ascii_lowercase().starts_with("on"),
                "SVG 含有事件处理器 {name}"
            );
            if name == "href" && !value.is_empty() && !value.starts_with('#') && tag != "a" {
                ensure!(
                    matches!(tag, "image" | "feImage") && value.starts_with("data:image/"),
                    "SVG 引用了外部资源"
                );
            }
            if name == "style" || value.contains('(') {
                validate_css(value)?;
            }
        }
    }
    let title = root
        .descendants()
        .find(|n| n.has_tag_name("title"))
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    Ok(title)
}

// SVG fences often contain an XML declaration, explanatory text, or an HTML
// wrapper. Isolate the first actual SVG element, then validate its own XML
// strictly. Its source range is for preview only; copy/download retain the fence.
fn rasterize(source: &str, kind: Kind) -> Result<Raster> {
    ensure!(source.len() <= MAX_SVG_BYTES, "SVG 源码超过 4 MiB");
    draw(svg_fragment(source)?, kind, MAX_PREVIEW_EDGE, 2.)
}

/// Standalone files are parsed as complete SVG documents. Only diagram fences allow wrappers.
pub(super) fn image(bytes: &[u8], edge: Option<u32>) -> Result<Raster> {
    ensure!(bytes.len() <= MAX_SVG_BYTES, "SVG 源码超过 4 MiB");
    let source = std::str::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .trim_start();
    draw(
        source,
        Kind::Svg,
        edge.map_or(MAX_SOURCE_EDGE, |e| e as f32),
        1.,
    )
}

fn draw(source: &str, kind: Kind, max_edge: f32, max_scale: f32) -> Result<Raster> {
    let original = parse_xml(source)?;
    let title = validate(&original)?;
    // Standalone SVGs sometimes omit xmlns. The release's HTML fragment parser
    // supplies it, whereas usvg expects an SVG namespace in its XML input.
    let namespaced;
    let doc = if original.root_element().tag_name().namespace().is_none() {
        let insert = original.root_element().range().start + 4;
        namespaced = format!(
            "{} xmlns=\"http://www.w3.org/2000/svg\"{}",
            &source[..insert],
            &source[insert..]
        );
        parse_xml(&namespaced)?
    } else {
        original
    };
    let invalid = AtomicBool::new(false);
    let image_pixels = AtomicUsize::new(0);
    let options = usvg::Options {
        style_sheet: (kind == Kind::Mermaid).then(|| ".node rect { rx: 6px; ry: 6px; }".to_owned()),
        font_family: "Inter".to_owned(),
        fontdb: crate::assets::VECTOR_FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| {
                invalid.store(true, Ordering::Relaxed);
                None
            }),
            resolve_data: Box::new(|mime, bytes, _| {
                let media = imagesize::image_type(&bytes).ok();
                let matches = matches!(
                    (mime, media),
                    ("image/png", Some(imagesize::ImageType::Png))
                        | ("image/jpeg", Some(imagesize::ImageType::Jpeg))
                        | ("image/gif", Some(imagesize::ImageType::Gif))
                        | ("image/webp", Some(imagesize::ImageType::Webp))
                );
                if !matches {
                    invalid.store(true, Ordering::Relaxed);
                    return None;
                }
                let size = imagesize::blob_size(&bytes).ok();
                let admitted = size.is_some_and(|s| {
                    let pixels = s.width.saturating_mul(s.height);
                    s.width <= 4096
                        && s.height <= 4096
                        && pixels <= MAX_EMBEDDED_PIXELS
                        && image_pixels
                            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                                used.checked_add(pixels)
                                    .filter(|sum| *sum <= MAX_EMBEDDED_PIXELS * 2)
                            })
                            .is_ok()
                });
                if !admitted {
                    invalid.store(true, Ordering::Relaxed);
                    return None;
                }
                Some(match mime {
                    "image/png" => usvg::ImageKind::PNG(bytes),
                    "image/jpeg" => usvg::ImageKind::JPEG(bytes),
                    "image/webp" => usvg::ImageKind::WEBP(bytes),
                    "image/gif" => usvg::ImageKind::GIF(bytes),
                    _ => {
                        invalid.store(true, Ordering::Relaxed);
                        return None;
                    }
                })
            }),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &options).context("无法解析 SVG 图形")?;
    ensure!(
        !invalid.load(Ordering::Relaxed),
        "SVG 含有无效、过大或不支持的内嵌图片"
    );
    let (width, height) = (tree.size().width(), tree.size().height());
    ensure!(
        width.is_finite()
            && height.is_finite()
            && width > 0.
            && height > 0.
            && width.max(height) <= MAX_SOURCE_EDGE,
        "SVG 画布超出范围（最长边 32768）"
    );
    let scale = (max_edge / width.max(height)).min(max_scale);
    ensure!(
        (width * scale).ceil() * (height * scale).ceil() <= 16_777_216.,
        "SVG 原始画布过大"
    );
    let mut pixmap = tiny_skia::Pixmap::new(
        (width * scale).ceil().max(1.) as u32,
        (height * scale).ceil().max(1.) as u32,
    )
    .context("无法分配图表画布")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(Raster {
        png: pixmap.encode_png()?,
        width,
        height,
        title,
    })
}

pub(super) fn preview(kind: Kind, src: &str, colors: Colors) -> Result<Raster> {
    match kind {
        Kind::Svg => rasterize(src, kind),
        Kind::Mermaid => rasterize(&mermaid(src, colors)?, kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: Colors = Colors {
        surface: 0xffffff,
        subtle: 0xeeeeee,
        foreground: 0x191919,
        border: 0xbbbbbb,
        line: 0x777777,
    };

    #[test]
    fn standalone_svg_uses_its_own_canvas_and_only_embedded_resources() {
        let bytes = br#"<svg viewBox="0 0 400 200"><rect width="400" height="200"/></svg>"#;
        let thumb = image(bytes, Some(96)).unwrap();
        assert_eq!((thumb.width, thumb.height), (400., 200.));
        let png = tiny_skia::Pixmap::decode_png(&thumb.png).unwrap();
        assert_eq!((png.width(), png.height()), (96, 48));
        let full = tiny_skia::Pixmap::decode_png(&image(bytes, None).unwrap().png).unwrap();
        assert_eq!((full.width(), full.height()), (400, 200));
        for source in [
            r#"<html><svg width="8" height="8"/></html>"#,
            r#"<svg><image href="https://example.com/a.png"/></svg>"#,
            r#"<svg><script>console.log(1)</script></svg>"#,
            r#"<svg width="32768" height="32768"/>"#,
        ] {
            assert!(image(source.as_bytes(), None).is_err());
        }
    }

    #[test]
    fn plain_svg_preserves_geometry_transparency_internal_references_and_title() {
        let src = r##"<svg viewBox="0 0 20 10"><title>红点</title><defs><circle id="dot" cx="10" cy="5" r="4"/></defs><use href="#dot" fill="#d02010"/></svg>"##;
        let r = preview(Kind::Svg, src, THEME).unwrap();
        assert_eq!((r.width, r.height), (20., 10.));
        assert_eq!(r.title.as_deref(), Some("红点"));
        let pixmap = tiny_skia::Pixmap::decode_png(&r.png).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (40, 20));
        assert_eq!(pixmap.pixel(0, 0).unwrap().alpha(), 0);
        let center = pixmap.pixel(20, 10).unwrap();
        assert_eq!(
            (center.red(), center.green(), center.blue(), center.alpha()),
            (208, 32, 16, 255)
        );
    }

    #[test]
    fn svg_fragments_select_the_first_real_element_and_leave_the_payload_untouched() {
        let input = "intro <!-- <svg width='900'/> --><div><svg width='4' height='2'><svg viewBox='0 0 2 2'/></svg></div><b>tail</b>";
        assert_eq!(
            svg_fragment(input).unwrap(),
            "<svg width='4' height='2'><svg viewBox='0 0 2 2'/></svg>"
        );
        let r = preview(Kind::Svg, input, THEME).unwrap();
        assert_eq!((r.width, r.height), (4., 2.));
    }

    #[test]
    fn mermaid_renders_flow_sequence_state_class_and_pie_as_nonempty_rasters() {
        for src in [
            "flowchart LR\n  A[输入] --> B[输出]",
            "sequenceDiagram\n Alice->>Bob: Hello\n Bob-->>Alice: OK",
            "stateDiagram-v2\n [*] --> Working\n Working --> [*]",
            "classDiagram\n  Animal <|-- Bird",
            "pie title Test\n \"One\": 100\n \"Two\": 50",
        ] {
            let r = preview(Kind::Mermaid, src, THEME)
                .unwrap_or_else(|e| panic!("{}: {e:#}", src.lines().next().unwrap()));
            assert!(r.width > 10. && r.height > 10.);
            let p = tiny_skia::Pixmap::decode_png(&r.png).unwrap();
            let mut painted = p.pixels().iter().filter(|px| px.alpha() > 0);
            let first = painted.next().expect("content");
            assert!(
                painted.any(|px| px != first),
                "expected visible paths/text for {src}"
            );
        }
    }

    #[test]
    fn embedded_raster_is_in_memory_and_its_declared_type_must_match() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let mut data = tiny_skia::Pixmap::new(2, 2).unwrap();
        data.fill(tiny_skia::Color::from_rgba8(30, 80, 150, 255));
        let encoded = STANDARD.encode(data.encode_png().unwrap());
        let src = format!(
            "<svg width='2' height='2'><image width='2' height='2' href='data:image/png;base64,{encoded}'/></svg>"
        );
        let rendered = preview(Kind::Svg, &src, THEME).unwrap();
        let picture = tiny_skia::Pixmap::decode_png(&rendered.png).unwrap();
        let pixel = picture.pixel(1, 1).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (30, 80, 150));
        assert!(preview(Kind::Svg, &src.replace("image/png", "image/jpeg"), THEME).is_err());
    }

    #[test]
    fn invalid_svg_and_mermaid_surface_the_parser_error() {
        assert!(
            format!(
                "{:#}",
                preview(Kind::Svg, "<svg><g></svg>", THEME).err().unwrap()
            )
            .contains("SVG XML")
        );
        assert!(preview(Kind::Mermaid, "this is not a diagram", THEME).is_err());
    }

    #[test]
    fn external_active_or_oversized_svg_resources_never_render() {
        for src in [
            "<svg><image href='file:///not-used.png'/></svg>",
            "<svg><image href='https://example.invalid/image.png'/></svg>",
            "<svg><style>@import 'https://example.invalid/a.css';</style></svg>",
            "<svg><rect fill='url(https://example.invalid/color)'/></svg>",
            "<svg><rect onload='unused()'/></svg>",
            "<svg><foreignObject><body>text</body></foreignObject></svg>",
            "<svg><script>unused()</script></svg>",
            "<svg width='100000' height='1'/>",
            "<svg width='1' height='1'><image width='1' height='1' href='data:image/svg+xml,%3Csvg/%3E'/></svg>",
            "<!DOCTYPE svg [<!ENTITY a 'no'>]><svg><title>&a;</title></svg>",
        ] {
            assert!(preview(Kind::Svg, src, THEME).is_err(), "{src}");
        }
        assert!(preview(Kind::Mermaid, &"a".repeat(MAX_MERMAID_BYTES + 1), THEME).is_err());
        let src = "<svg><g>".to_string() + &"<g>".repeat(129) + &"</g>".repeat(130) + "</svg>";
        assert!(preview(Kind::Svg, &src, THEME).is_err());
    }

    #[test]
    fn renderer_bounds_the_raster_and_uses_host_theme_colors() {
        let r = preview(
            Kind::Svg,
            "<svg width='12000' height='60'><rect width='100%' height='100%'/></svg>",
            THEME,
        )
        .unwrap();
        let p = tiny_skia::Pixmap::decode_png(&r.png).unwrap();
        assert_eq!(p.width(), 2048);
        assert!(p.height() <= 11);
        let src = "flowchart LR\n A --> B";
        let other = Colors {
            surface: 0x191919,
            foreground: 0xeeeeee,
            ..THEME
        };
        assert_ne!(
            preview(Kind::Mermaid, src, THEME).unwrap().png,
            preview(Kind::Mermaid, src, other).unwrap().png
        );
    }
}
