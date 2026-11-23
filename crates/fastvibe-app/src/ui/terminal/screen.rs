use super::*;

#[derive(Default)]
pub(super) struct DeviceReplies(pub(super) Vec<u8>);

impl vt100::Callbacks for DeviceReplies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        intermediate: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        if intermediate.is_some() {
            return;
        }
        let arg = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (prefix, arg, command) {
            (None, 6, 'n') => {
                let (r, c) = screen.cursor_position();
                self.0
                    .extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
            }
            (None, 5, 'n') => self.0.extend_from_slice(b"\x1b[0n"),
            (None, 0, 'c') => self.0.extend_from_slice(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

fn ansi_color(value: vt100::Color, default: Hsla, cx: &gpui_kit::App) -> Hsla {
    let theme = cx.theme();
    let (r, g, b) = match value {
        vt100::Color::Default => return default,
        vt100::Color::Rgb(r, g, b) => (r, g, b),
        vt100::Color::Idx(i @ 0..=15) => {
            let (black, white) = if theme.is_dark() {
                (theme.background, theme.foreground)
            } else {
                (theme.foreground, theme.background)
            };
            let mut color = [
                black,
                theme.danger,
                theme.success,
                theme.warning,
                theme.info,
                theme.chart_4,
                theme.chart_2,
                white,
            ][(i % 8) as usize];
            if i >= 8 {
                color.l = (color.l + if theme.is_dark() { 0.13 } else { -0.13 }).clamp(0., 1.);
            }
            return color;
        }
        vt100::Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let level = |i: u8| if i == 0 { 0 } else { 55 + i * 40 };
            (level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        vt100::Color::Idx(i) => {
            let v = 8 + (i - 232) * 10;
            (v, v, v)
        }
    };
    rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
}

impl TerminalPane {
    pub(super) fn render_screen(&self, mono: &Font, window: &Window, cx: &Context<Self>) -> Div {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let cursor = screen.cursor_position();
        let show_cursor = !self.exited
            && !screen.hide_cursor()
            && screen.scrollback() == 0
            && self.focus.is_focused(window);
        let mut grid = div().relative().size_full();
        for row in 0..rows.get() {
            let mut text = String::new();
            let mut runs: Vec<TextRun> = Vec::new();
            let mut previous = None;
            for col in 0..cols.get() {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let contents = if cell.contents().is_empty() {
                    " "
                } else {
                    cell.contents()
                };
                let mut fg = ansi_color(cell.fgcolor(), cx.theme().foreground, cx);
                let mut bg = ansi_color(cell.bgcolor(), cx.theme().background, cx);
                if cell.inverse() ^ (show_cursor && cursor == (row, col)) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = fg.opacity(0.6);
                }
                let style = (fg, bg, cell.bold(), cell.italic(), cell.underline());
                text.push_str(contents);
                if previous == Some(style)
                    && let Some(run) = runs.last_mut()
                {
                    run.len += contents.len();
                    continue;
                }
                previous = Some(style);
                let mut font = mono.clone();
                if cell.bold() {
                    font.weight = FontWeight::BOLD;
                }
                if cell.italic() {
                    font.style = FontStyle::Italic;
                }
                runs.push(TextRun {
                    len: contents.len(),
                    font,
                    color: fg,
                    background_color: (bg != cx.theme().background).then_some(bg),
                    underline: cell.underline().then_some(UnderlineStyle {
                        thickness: gpui_kit::px(1.),
                        ..Default::default()
                    }),
                    strikethrough: None,
                });
            }
            grid = grid.child(
                div()
                    .h(LINE_HEIGHT)
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_runs(runs)),
            );
        }
        if !self.marked.is_empty() {
            grid = grid.child(
                div()
                    .absolute()
                    .top(LINE_HEIGHT * f32::from(cursor.0))
                    .left(self.cell_width * f32::from(cursor.1))
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().foreground)
                    .underline()
                    .child(self.marked.clone()),
            );
        }
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn interprets_split_unicode_color_and_cursor_reports() {
        let mut parser = vt100::Parser::new_with_callbacks(
            vt100::Parser::DEFAULT_ROWS,
            vt100::Parser::DEFAULT_COLS,
            10,
            DeviceReplies::default(),
        );
        let bytes = "\x1b[38;2;1;2;3m好\x1b[6n".as_bytes();
        for chunk in bytes.chunks(2) {
            parser.process(chunk);
        }
        assert_eq!(parser.screen().contents(), "好");
        assert_eq!(
            parser.screen().cell(0, 0).unwrap().fgcolor(),
            vt100::Color::Rgb(1, 2, 3)
        );
        assert_eq!(parser.callbacks().0, b"\x1b[1;3R");
        parser.process(b"\x1b[?1049h");
        assert!(parser.screen().alternate_screen());
        parser.process(b"\x1b[?1049l");
        assert_eq!(parser.screen().contents(), "好");
    }
}
