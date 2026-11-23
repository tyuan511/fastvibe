//! A file mention can open at a line in a recorded working directory.
use super::*;
use gpui_kit::base::{RangeHighlight, TextView, TextViewState};
use std::ops::Range;

fn line_range(text: &str, (first, last): (usize, usize)) -> Option<Range<usize>> {
    let mut lines = text.split_inclusive('\n');
    let mut start = 0;
    for _ in 1..first {
        start += lines.next()?.len();
    }
    let line = lines.next()?;
    let mut end = start + line.len();
    for line in lines.take(last.saturating_sub(first)) {
        end += line.len();
    }
    let selected = &text[start..end];
    let body = selected
        .strip_suffix("\r\n")
        .or_else(|| selected.strip_suffix('\n'))
        .unwrap_or(selected);
    Some(start..start + body.len())
}

pub(super) struct Code {
    view: Entity<TextViewState>,
    target: Option<(usize, usize)>,
    _observe: Subscription,
}
impl Code {
    pub fn new(text: &str, lines: (usize, usize), cx: &mut Context<Self>) -> Self {
        let source = transcript::fenced_code(text);
        let view = cx.new(|cx| TextViewState::markdown(&source, cx).scrollable(true));
        let observe = cx.observe(&view, |state, _, cx| state.reveal(cx));
        let mut code = Self {
            view,
            target: Some(lines),
            _observe: observe,
        };
        code.reveal(cx);
        code
    }
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target else { return };
        let doc = self.view.read(cx).rendered_text();
        if doc.is_empty() {
            return;
        }
        self.target = None;
        let range = line_range(doc.as_str(), target).unwrap_or(doc.len()..doc.len());
        let color = cx.theme().selection;
        self.view.update(cx, |v, cx| {
            if !range.is_empty() {
                let _ = v.set_range_highlights(vec![RangeHighlight::new(range.clone(), color)], cx);
            }
            let _ = v.reveal_range(range, cx);
        });
    }
}
impl Render for Code {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        transcript::code_style(TextView::new(&self.view).scrollable(true), cx).size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::line_range;
    #[test]
    fn file_line_targets_use_utf8_offsets_and_clamp_the_last_line() {
        let text = "一\r\n🦊\r\n\r\n末";
        for (range, value) in [
            ((1, 1), "一"),
            ((2, 3), "🦊\r\n"),
            ((3, 3), ""),
            ((4, usize::MAX), "末"),
        ] {
            assert_eq!(&text[line_range(text, range).unwrap()], value);
        }
        assert_eq!(line_range(text, (6, 7)), None);
    }
}
