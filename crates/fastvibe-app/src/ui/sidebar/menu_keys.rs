use super::*;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub(in crate::ui) enum Shortcut {
    Letter(&'static str),
    Stop,
    Reveal,
    Terminal,
    Split { below: bool },
    Delete,
}

impl Shortcut {
    fn matches(self, stroke: &Keystroke) -> bool {
        let key = stroke.key.as_str();
        // Fn can turn Backspace into forward Delete on compact keyboards.
        let modifiers = Modifiers {
            function: false,
            ..stroke.modifiers
        };
        let primary = selection::platform_modifier(modifiers);
        match self {
            Self::Letter(letter) => key.eq_ignore_ascii_case(letter) && !modifiers.modified(),
            Self::Stop => key == "." && primary && !modifiers.shift && !modifiers.alt,
            Self::Reveal => {
                key.eq_ignore_ascii_case("r") && primary && modifiers.alt && !modifiers.shift
            }
            Self::Terminal => {
                key == "`"
                    && modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !modifiers.shift
            }
            Self::Split { below } => {
                key == "\\" && primary && !modifiers.alt && modifiers.shift == below
            }
            Self::Delete => {
                matches!(key, "backspace" | "delete")
                    && (!modifiers.modified() || (primary && !modifiers.alt && !modifiers.shift))
            }
        }
    }

    fn label(self) -> SharedString {
        let mac = cfg!(target_os = "macos");
        match self {
            Self::Letter(letter) => letter.to_ascii_uppercase().into(),
            Self::Stop if mac => "⌘.".into(),
            Self::Stop => "Ctrl+.".into(),
            Self::Reveal if mac => "⌥⌘R".into(),
            Self::Reveal => "Alt+Ctrl+R".into(),
            Self::Terminal if mac => "⌃`".into(),
            Self::Terminal => "Ctrl+`".into(),
            Self::Split { below: false } if mac => "⌘\\".into(),
            Self::Split { below: true } if mac => "⇧⌘\\".into(),
            Self::Split { below: false } => "Ctrl+\\".into(),
            Self::Split { below: true } => "Shift+Ctrl+\\".into(),
            Self::Delete if mac => "⌫".into(),
            Self::Delete => "Backspace".into(),
        }
    }
}

type Action = Rc<dyn Fn(Modifiers, &mut Window, &mut gpui_kit::App)>;

/// Only the currently focused menu handles these accelerators. The same
/// callback backs the menu item and its shortcut.
#[derive(Default)]
pub(in crate::ui) struct MenuKeys(Vec<(Shortcut, Action)>);

impl MenuKeys {
    pub(in crate::ui) fn fork_items(
        &mut self,
        menu: PopupMenu,
        label: &'static str,
        worktree: bool,
        enabled: bool,
        launch: impl Fn(ForkLocation, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> PopupMenu {
        let launch = Rc::new(launch);
        let primary = launch.clone();
        let icon = "icons/hugeicons/git-branch.svg";
        let menu = menu.item(self.item(
            if worktree {
                "在新工作树中分叉"
            } else {
                label
            },
            app_icon(icon),
            Shortcut::Letter("f"),
            enabled,
            move |_, window, cx| {
                primary(
                    if worktree {
                        ForkLocation::NewWorktree
                    } else {
                        ForkLocation::Same
                    },
                    window,
                    cx,
                )
            },
        ));
        if worktree {
            return menu.item(
                PopupMenuItem::new("在同一个工作树中分叉")
                    .icon(app_icon(icon).size(crate::ui::tokens::ICON_MD))
                    .disabled(!enabled)
                    .on_click(move |_, window, cx| launch(ForkLocation::Same, window, cx)),
            );
        }
        menu
    }

    pub(in crate::ui) fn reveal_folder(&mut self, folder: PathBuf) -> PopupMenuItem {
        self.item(
            if cfg!(target_os = "macos") {
                "在访达中显示"
            } else {
                "在文件管理器中显示"
            },
            app_icon("icons/hugeicons/folder-open.svg"),
            Shortcut::Reveal,
            true,
            move |_, window, cx| {
                if folder.is_dir() {
                    cx.reveal_path(&folder);
                } else {
                    window.push_notification(Notification::error("工作目录不存在"), cx);
                }
            },
        )
    }

    pub(in crate::ui) fn item(
        &mut self,
        label: impl Into<SharedString>,
        icon: Icon,
        shortcut: Shortcut,
        enabled: bool,
        action: impl Fn(Modifiers, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> PopupMenuItem {
        let action: Action = Rc::new(action);
        if enabled {
            self.0.push((shortcut, action.clone()));
        }
        let label = label.into();
        let hint = shortcut.label();
        let destructive = matches!(shortcut, Shortcut::Delete | Shortcut::Stop);
        PopupMenuItem::element(move |_, cx| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .when(destructive, |row| row.text_color(cx.theme().danger))
                .child(label.clone())
                .child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .text_color(cx.theme().muted_foreground)
                        .child(hint.clone()),
                )
        })
        .icon(icon.size(px(15.)))
        .disabled(!enabled)
        .on_click(move |event, window, cx| action(event.modifiers(), window, cx))
    }

    pub(in crate::ui) fn install(self, menu: &PopupMenu, cx: &mut Context<PopupMenu>) {
        if self.0.is_empty() {
            return;
        }
        let focus = menu.focus_handle(cx);
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if !focus.is_focused(window) {
                return;
            }
            let Some((_, action)) = self.0.iter().find(|(key, _)| key.matches(&event.keystroke))
            else {
                return;
            };
            focus.dispatch_action(&gpui_kit::base::actions::Cancel, window, cx);
            action(event.keystroke.modifiers, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        });
        cx.on_release(move |_, _| drop(keys)).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Keystroke, Modifiers, Shortcut};

    #[test]
    fn delete_and_rename_shortcuts_require_the_exact_modifiers() {
        let main = if cfg!(target_os = "macos") {
            Modifiers {
                platform: true,
                ..Default::default()
            }
        } else {
            Modifiers {
                control: true,
                ..Default::default()
            }
        };
        let stroke = |key: &str, modifiers| Keystroke {
            key: key.into(),
            key_char: None,
            modifiers,
        };
        assert!(Shortcut::Delete.matches(&stroke("backspace", Modifiers::default())));
        assert!(Shortcut::Delete.matches(&stroke("delete", main)));
        assert!(Shortcut::Delete.matches(&stroke(
            "delete",
            Modifiers {
                function: true,
                ..Default::default()
            }
        )));
        assert!(!Shortcut::Delete.matches(&stroke(
            "backspace",
            Modifiers {
                shift: true,
                ..main
            }
        )));
        assert!(!Shortcut::Letter("r").matches(&stroke("r", Modifiers { alt: true, ..main })));
        assert!(Shortcut::Reveal.matches(&stroke("r", Modifiers { alt: true, ..main })));
        assert!(Shortcut::Split { below: false }.matches(&stroke("\\", main)));
        let shifted = Modifiers {
            shift: true,
            ..main
        };
        assert!(!Shortcut::Split { below: false }.matches(&stroke("\\", shifted)));
        assert!(Shortcut::Split { below: true }.matches(&stroke("\\", shifted)));
    }
}
