use super::*;
use std::ops::Range;

impl TerminalPane {
    pub(super) fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &e.keystroke;
        let m = &k.modifiers;
        if !cfg!(target_os = "macos") && m.control && !m.alt && !m.shift && k.key == "w" {
            // The window routes its close shortcut to the focused terminal.
            return;
        }
        if m.platform || (m.control && m.shift && matches!(k.key.as_str(), "c" | "v")) {
            match k.key.as_str() {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|x| x.text()) {
                        self.paste_text(&text, cx);
                    }
                }
                "c" => cx
                    .write_to_clipboard(ClipboardItem::new_string(self.parser.screen().contents())),
                _ => return,
            }
        } else {
            if !self.marked.is_empty() {
                return;
            }
            let Some(bytes) = terminal_key(k, self.parser.screen().application_cursor()) else {
                return;
            };
            self.write(bytes, cx);
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    pub(super) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.replace("\r\n", "\n").replace('\u{1b}', "");
        let bytes = if self.parser.screen().bracketed_paste() {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.replace('\n', "\r").into_bytes()
        };
        self.write(bytes, cx);
    }
}

fn terminal_key(key: &Keystroke, application_cursor: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    let k = key.key.as_str();
    if m.control && k.len() == 1 {
        let ascii = k.as_bytes()[0].to_ascii_uppercase();
        if (b'@'..=b'_').contains(&ascii) || ascii == b' ' {
            return Some(vec![ascii & 0x1f]);
        }
    }
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let special = match k {
        "up" | "down" | "left" | "right" | "home" | "end" => {
            let c = match k {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                "left" => 'D',
                "home" => 'H',
                _ => 'F',
            };
            if modifier > 1 {
                format!("\x1b[1;{modifier}{c}")
            } else {
                format!("\x1b{}{c}", if application_cursor { 'O' } else { '[' })
            }
        }
        "enter" => "\r".into(),
        "escape" => "\x1b".into(),
        "backspace" => "\x7f".into(),
        "tab" if m.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "insert" | "delete" | "pageup" | "pagedown" => {
            let n = match k {
                "insert" => 2,
                "delete" => 3,
                "pageup" => 5,
                _ => 6,
            };
            if modifier > 1 {
                format!("\x1b[{n};{modifier}~")
            } else {
                format!("\x1b[{n}~")
            }
        }
        "f1" | "f2" | "f3" | "f4" => {
            let f = match k {
                "f1" => 'P',
                "f2" => 'Q',
                "f3" => 'R',
                _ => 'S',
            };
            if modifier > 1 {
                format!("\x1b[1;{modifier}{f}")
            } else {
                format!("\x1bO{f}")
            }
        }
        "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            let n = match k {
                "f5" => 15,
                "f6" => 17,
                "f7" => 18,
                "f8" => 19,
                "f9" => 20,
                "f10" => 21,
                "f11" => 23,
                _ => 24,
            };
            if modifier > 1 {
                format!("\x1b[{n};{modifier}~")
            } else {
                format!("\x1b[{n}~")
            }
        }
        "space" if m.control => return Some(vec![0]),
        _ => return None, // Printable text (including composition) is delivered by the platform input handler.
    };
    Some(special.into_bytes())
}

impl EntityInputHandler for TerminalPane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<_> = self.marked.encode_utf16().collect();
        let range = range.start.min(utf16.len())..range.end.min(utf16.len());
        *adjusted = Some(range.clone());
        utf16.get(range).map(String::from_utf16_lossy)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.marked_selection.clone(),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let text = std::mem::take(&mut self.marked);
        self.marked_selection = 0..0;
        self.write(text.into_bytes(), cx);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.marked_selection = 0..0;
        self.write(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
        let end = text.encode_utf16().count();
        self.marked_selection = selection
            .map(|r| r.start.min(end)..r.end.min(end))
            .unwrap_or(end..end);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (row, col) = self.parser.screen().cursor_position();
        Some(Bounds::new(
            bounds.origin
                + point(
                    self.cell_width * f32::from(col),
                    LINE_HEIGHT * f32::from(row),
                ),
            size(self.cell_width, LINE_HEIGHT),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text, cx);
        }
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        !self.exited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn translates_shell_control_keys_and_leaves_printable_text_to_the_ime() {
        let sequence =
            |key, application| terminal_key(&Keystroke::parse(key).unwrap(), application);
        assert_eq!(sequence("ctrl-c", false), Some(vec![3]));
        assert_eq!(sequence("up", false), Some(b"\x1b[A".to_vec()));
        assert_eq!(sequence("up", true), Some(b"\x1bOA".to_vec()));
        assert_eq!(sequence("shift-tab", false), Some(b"\x1b[Z".to_vec()));
        assert_eq!(sequence("ctrl-right", true), Some(b"\x1b[1;5C".to_vec()));
        assert_eq!(sequence("x", false), None);
    }
}
