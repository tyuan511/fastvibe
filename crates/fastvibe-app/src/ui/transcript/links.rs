//! Boundaries of web addresses embedded in transcript text.
use super::*;
use crate::ui::prompt_chips::url_in_text;
use gpui_kit::component::tooltip::Tooltip;
use quick_xml::escape::escape;

pub(super) fn target_tooltip(
    href: &SharedString,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyView {
    let Some(url) = web_url(href) else {
        return Tooltip::new("此链接无法打开").build(window, cx);
    };
    Tooltip::element(move |_, cx| {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(app_icon("icons/hugeicons/link-square.svg").size(px(12.)))
                    .child("在默认浏览器中打开"),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(url.clone()),
            )
    })
    .max_w(px(448.))
    .build(window, cx)
}

/// GPUI's native rich-text view can make web addresses selectable and clickable together.
/// Everything else in a diagnostic is literal, including text that resembles markup.
fn linked_notice(text: &str) -> Option<String> {
    let literal = |html: &mut String, value: &str| {
        for line in value.split_inclusive('\n') {
            if let Some(line) = line.strip_suffix('\n') {
                html.push_str(&escape(line.strip_suffix('\r').unwrap_or(line)));
                html.push_str("<br>");
            } else {
                html.push_str(&escape(line));
            }
        }
    };
    let mut html = String::new();
    let mut copied = 0;
    for (colon, _) in text.match_indices("://") {
        let Some(start) = ["https", "http"].iter().find_map(|scheme| {
            let start = colon.checked_sub(scheme.len())?;
            text.get(start..colon)?
                .eq_ignore_ascii_case(scheme)
                .then_some(start)
        }) else {
            continue;
        };
        if start < copied || text[..start].ends_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let label = url_in_text(&text[start..]);
        let Some(url) = web_url(label) else { continue };
        literal(&mut html, &text[copied..start]);
        html.push_str("<a href=\"");
        html.push_str(&escape(url.as_str()));
        html.push_str("\">");
        html.push_str(&escape(label));
        html.push_str("</a>");
        copied = start + label.len();
    }
    if copied == 0 {
        return None;
    }
    literal(&mut html, &text[copied..]);
    Some(html)
}

pub(super) fn notice_text(key: String, text: &str, title: bool) -> AnyElement {
    let id = SharedString::from(key);
    let Some(rich) = linked_notice(text) else {
        return gpui_kit::base::SelectableText::new(id, text.to_owned()).into_any_element();
    };
    TextView::html(id, rich)
        .selectable(true)
        .text_size(px(if title { 13. } else { 12. }))
        .line_height(px(if title { 20. } else { 17.4 }))
        .link_tooltip(target_tooltip)
        .on_link_click(|href, _, _, cx| {
            if let Some(url) = web_url(href) {
                cx.open_url(&url);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::linked_notice;
    #[test]
    fn notices_preserve_literal_diagnostics_and_only_link_web_addresses() {
        let text = "失败 <img src='file:/foo'>\r\n详情 HTTPS://example.org/a_(b)?x=1&y=2)。";
        assert_eq!(
            linked_notice(text).as_deref(),
            Some(
                "失败 &lt;img src=&apos;file:/foo&apos;&gt;<br>详情 <a href=\"https://example.org/a_(b)?x=1&amp;y=2\">HTTPS://example.org/a_(b)?x=1&amp;y=2</a>)。"
            )
        );
        assert!(
            linked_notice("file:///tmp/logs custom://example 另见 https://name@example.org")
                .is_none()
        );
        assert!(linked_notice("prefixhttps://example.org").is_none());
        assert_eq!(
            linked_notice("https://one.org/https://two.org 和 https://three.org")
                .unwrap()
                .matches("<a href=")
                .count(),
            2
        );
    }
}
