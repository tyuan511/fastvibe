//! Keyboard help uses the same send preference as the three prompt editors.
use super::*;
use gpui_kit::component::FocusableExt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    General,
    Sessions,
    Composer,
    Terminal,
}
impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Sessions => "会话",
            Self::Composer => "输入框",
            Self::Terminal => "终端",
        }
    }
}

struct Shortcut {
    group: Group,
    action: &'static str,
    chord: &'static str,
}
fn shortcuts(keys: SendKey) -> Vec<Shortcut> {
    use Group::*;
    [
        (General, "新建会话", "Mod+N"),
        (General, "搜索工作区", "Mod+K"),
        (General, "打开项目文件夹", "Mod+O"),
        (General, "设置", "Mod+,"),
        (General, "展开或收起侧栏", "Mod+B"),
        (
            General,
            "后退",
            if cfg!(target_os = "macos") {
                "Mod+["
            } else {
                "Alt+←"
            },
        ),
        (
            General,
            "前进",
            if cfg!(target_os = "macos") {
                "Mod+]"
            } else {
                "Alt+→"
            },
        ),
        (General, "查看快捷键", "Mod+/"),
        (General, "关闭当前项", "Mod+W"),
        (Sessions, "聚焦窗格", "Mod+1–9"),
        (Sessions, "在会话中查找", "Mod+F"),
        (Sessions, "停止当前回复或拒绝审批", "Esc"),
        (Sessions, "选择待回答问题的选项", "1–9"),
        (Composer, "发送消息或加入队列", keys.send_shortcut()),
        (Composer, "立即跟进", keys.steer_shortcut()),
        (Composer, "换行", keys.newline_shortcut()),
        (Composer, "聚焦输入框", "Mod+L"),
        (Composer, "切换侧聊", "Mod+J"),
        (Composer, "添加文件", "Mod+U"),
        (Composer, "打开添加菜单", "Mod+Shift+A"),
        (Composer, "切换权限模式", "Shift+Tab"),
        (Composer, "切换推理强度", "Alt+E"),
        (Terminal, "切换终端", "Ctrl+`"),
    ]
    .map(|(group, action, chord)| Shortcut {
        group,
        action,
        chord,
    })
    .into()
}

fn key_parts(chord: &str) -> Vec<&str> {
    // Native labels such as ⇧⌘Enter and the portable definition Mod+Shift+A
    // produce the same individual key caps.
    let mut caps = Vec::new();
    for mut part in chord.split('+') {
        while let Some((symbol, tail)) = part
            .strip_prefix('⇧')
            .map(|s| ("⇧", s))
            .or_else(|| part.strip_prefix('⌘').map(|s| ("⌘", s)))
        {
            caps.push(symbol);
            part = tail;
        }
        if part.is_empty() {
            continue;
        }
        caps.push(match part {
            "Mod" if cfg!(target_os = "macos") => "⌘",
            "Mod" => "Ctrl",
            "Shift" if cfg!(target_os = "macos") => "⇧",
            "Alt" if cfg!(target_os = "macos") => "⌥",
            "Enter" => "↵",
            other => other,
        });
    }
    caps
}
fn searchable(text: &str) -> String {
    text.to_lowercase()
        .replace("command", "cmd")
        .replace('⌘', "cmd")
        .replace('⇧', "shift")
        .replace('↵', "enter")
        .replace('⌥', "alt")
        .replace("option", "alt")
        .replace("control", "ctrl")
        .replace(
            "mod",
            if cfg!(target_os = "macos") {
                "cmd"
            } else {
                "ctrl"
            },
        )
        .replace([' ', '+'], "")
}
impl Shortcut {
    fn matches(&self, query: &str) -> bool {
        let needle = searchable(query.trim());
        needle.is_empty()
            || searchable(self.action).contains(&needle)
            || searchable(self.group.label()).contains(&needle)
            || searchable(self.chord).contains(&needle)
    }
}

struct ShortcutDialog {
    search: Entity<InputState>,
    rows: Vec<Shortcut>,
    _edits: Subscription,
}
impl ShortcutDialog {
    fn new(keys: SendKey, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("搜索操作或快捷键…"));
        let edits = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        });
        Self {
            search,
            rows: shortcuts(keys),
            _edits: edits,
        }
    }
    fn group(&self, group: Group, query: &str, cx: &Context<Self>) -> Option<Div> {
        let mut rows = self
            .rows
            .iter()
            .filter(|r| r.group == group && r.matches(query))
            .peekable();
        rows.peek()?;
        Some(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .mb(px(4.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(group.label()),
                )
                .children(rows.map(|row| {
                    div()
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .border_b(px(0.5))
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .child(row.action),
                        )
                        .child(
                            div().flex().gap(px(3.)).children(
                                key_parts(row.chord)
                                    .into_iter()
                                    .map(|key| palette::kbd_chip(key.to_owned(), cx)),
                            ),
                        )
                })),
        )
    }
}
impl Render for ShortcutDialog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value();
        let usable = (w.viewport_size().width - px(68.)).min(px(776.));
        let clusters: &[&[Group]] = if usable >= px(720.) {
            &[
                &[Group::General],
                &[Group::Sessions, Group::Terminal],
                &[Group::Composer],
            ]
        } else if usable >= px(560.) {
            &[
                &[Group::General, Group::Sessions],
                &[Group::Composer, Group::Terminal],
            ]
        } else {
            &[&[
                Group::General,
                Group::Sessions,
                Group::Composer,
                Group::Terminal,
            ]]
        };
        let mut grid = div().flex().items_start().gap(px(28.));
        for cluster in clusters {
            let groups = cluster
                .iter()
                .filter_map(|g| self.group(*g, &query, cx))
                .collect::<Vec<_>>();
            if !groups.is_empty() {
                grid = grid.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(20.))
                        .children(groups),
                );
            }
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .capture_key_down(|e, w, cx| {
                if primary(&e.keystroke) && !e.keystroke.modifiers.shift && e.keystroke.key == "/" {
                    w.close_dialog(cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(
                Input::new(&self.search)
                    .focus_ring(false)
                    .small()
                    .h(px(32.))
                    .rounded(crate::ui::tokens::RADIUS_LG)
                    .cleanable(true)
                    .aria_label("搜索快捷键")
                    .prefix(app_icon("icons/hugeicons/search.svg").size(px(14.))),
            )
            .child(
                div()
                    .id("shortcut-list")
                    .max_h((w.viewport_size().height * 0.85 - px(165.)).clamp(px(64.), px(475.)))
                    .overflow_y_scroll()
                    .child(if self.rows.iter().any(|r| r.matches(&query)) {
                        grid
                    } else {
                        div()
                            .py(px(24.))
                            .text_center()
                            .text_color(cx.theme().muted_foreground)
                            .child("没有匹配的快捷键")
                    }),
            )
    }
}

pub(super) fn primary(k: &Keystroke) -> bool {
    !k.modifiers.alt
        && if cfg!(target_os = "macos") {
            k.modifiers.platform && !k.modifiers.control
        } else {
            k.modifiers.control && !k.modifiers.platform
        }
}

impl App {
    pub(super) fn open_shortcuts(&self, w: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.new(|cx| ShortcutDialog::new(self.controller.send_key(), w, cx));
        let field = panel.read(cx).search.clone();
        w.open_dialog(cx, move |dialog, w, _| {
            dialog
                .title("键盘快捷键")
                .close_button(false)
                .width(px(820.).min(w.viewport_size().width - px(24.)))
                .child(panel.clone())
                .footer(
                    Button::new("shortcuts-done")
                        .focus_ring(false)
                        .outline()
                        .small()
                        .label("完成")
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
        });
        w.defer(cx, move |w, cx| field.update(cx, |i, cx| i.focus(w, cx)));
    }

    pub(super) fn handle_extra_shortcuts(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if w.has_active_dialog(cx)
            || e.is_held
            || w.context_stack()
                .iter()
                .any(|ctx| ctx.contains("PopupMenu"))
        {
            return false;
        }
        let k = &e.keystroke;
        let terminal = w
            .context_stack()
            .iter()
            .any(|ctx| ctx.contains("EmbeddedTerminal"));
        let history = if cfg!(target_os = "macos") && primary(k) && !k.modifiers.shift {
            match k.key.as_str() {
                "[" => Some(false),
                "]" => Some(true),
                _ => None,
            }
        } else if !cfg!(target_os = "macos")
            && !terminal
            && k.modifiers.alt
            && !k.modifiers.shift
            && !k.modifiers.platform
            && !k.modifiers.control
        {
            match k.key.as_str() {
                "left" => Some(false),
                "right" => Some(true),
                _ => None,
            }
        } else {
            None
        };
        if let Some(forward) = history {
            self.navigate(forward, w, cx);
            return true;
        }
        if !primary(k) || (!cfg!(target_os = "macos") && terminal) {
            return false;
        }
        match (k.key.as_str(), k.modifiers.shift) {
            ("/", false) => self.open_shortcuts(w, cx),
            (",", false) => self.open_settings(w, cx),
            ("o", false) => self.add_project(w, cx),
            ("l", false) if self.page.is_none() && !terminal => {
                if let Some(p) = self.focused_peer() {
                    p.update(cx, |a, cx| a.focus_main_composer(w, cx));
                } else {
                    self.focus_main_composer(w, cx);
                }
            }
            ("a", true) if self.page.is_none() => {
                if let Some(p) = self.focused_peer() {
                    p.update(cx, |a, cx| a.open_add_menu(w, cx));
                } else {
                    self.open_add_menu(w, cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn focus_main_composer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .side_layout(self.panes.width())
            .is_some_and(|(_, overlay)| overlay)
        {
            self.close_side(w, cx);
        }
        self.draft.update(cx, |editor, cx| editor.focus(w, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{SendKey, key_parts, shortcuts};
    #[test]
    fn help_search_finds_the_keys_for_the_selected_send_mode() {
        let list = shortcuts(SendKey::ModEnter);
        let row = list.iter().find(|r| r.action == "立即跟进").unwrap();
        assert!(row.matches("跟进"));
        assert!(row.matches(if cfg!(target_os = "macos") {
            "Shift Command Enter"
        } else {
            "Control Shift Enter"
        }));
        assert!(!row.matches("Esc"));
        assert_eq!(key_parts("⇧⌘Enter"), ["⇧", "⌘", "↵"]);
        assert_eq!(key_parts("Ctrl+Shift+Enter").last(), Some(&"↵"));
    }
}
