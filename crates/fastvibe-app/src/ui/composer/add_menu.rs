//! The add menu belongs to the composer, so its position follows the entire card
//! and its available space ends at this pane, even when another pane has room.
use super::attachments::Pick;
use super::menu_motion::{Face, Frame, Placement};
use super::*;
use fastvibe_core::attachment::MAX_DRAFT_ATTACHMENTS;
use gpui_kit::base::{Button as MenuButton, DeferredPopover, GlobalState};
use gpui_kit::component::FocusableExt;

use super::menu_bounds::{TabBack, TabForward};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Files,
    Folders,
    Paths,
    Mention,
    Commands,
    SideChat,
}

impl Item {
    fn group(self) -> usize {
        match self {
            Self::Files | Self::Folders => 0,
            Self::Paths | Self::Mention | Self::Commands => 1,
            Self::SideChat => 2,
        }
    }

    fn face(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Files => (
                "添加文件",
                "icons/hugeicons/attachment.svg",
                if cfg!(target_os = "macos") {
                    "⌘U"
                } else {
                    "Ctrl+U"
                },
            ),
            Self::Folders => ("添加文件夹", "icons/hugeicons/folder-add.svg", ""),
            Self::Paths => (
                "引用文件或文件夹路径",
                "icons/hugeicons/folder-open.svg",
                "",
            ),
            Self::Mention => ("引用项目文件", "icons/hugeicons/at.svg", "@"),
            Self::Commands => ("斜杠命令", "icons/hugeicons/command-line.svg", "/"),
            Self::SideChat => (
                "在侧聊中提问",
                "icons/hugeicons/bubble-chat-question.svg",
                if cfg!(target_os = "macos") {
                    "⌘J"
                } else {
                    "Ctrl+J"
                },
            ),
        }
    }

    fn disabled(self, full: bool) -> bool {
        full && matches!(self, Self::Files | Self::Folders)
    }
}

fn items(commands: bool, side_chat: bool) -> Vec<Item> {
    let mut items = vec![Item::Files, Item::Folders, Item::Paths, Item::Mention];
    if commands {
        items.push(Item::Commands);
    }
    if side_chat {
        items.push(Item::SideChat);
    }
    items
}

fn menu_height(items: &[Item]) -> Pixels {
    let dividers = items
        .windows(2)
        .filter(|p| p[0].group() != p[1].group())
        .count();
    px(8. + items.len() as f32 * 28. + dividers as f32 * 8.5)
}

fn row_top(items: &[Item], active: Item) -> Pixels {
    let i = items.iter().position(|&item| item == active).unwrap_or(0);
    let dividers = items
        .windows(2)
        .take(i)
        .filter(|p| p[0].group() != p[1].group())
        .count();
    px(4. + i as f32 * 28. + dividers as f32 * 8.5)
}

#[derive(Debug, PartialEq, Eq)]
enum MenuKey {
    Move(usize),
    Pick(Item),
    Close,
}

fn menu_key(key: &Keystroke, choices: &[Item], active: Item) -> Option<MenuKey> {
    if key.modifiers.control || key.modifiers.platform || key.modifiers.alt {
        return None;
    }
    let last = choices.len().checked_sub(1)?;
    let i = choices.iter().position(|&item| item == active).unwrap_or(0);
    Some(match key.key.as_str() {
        "up" => MenuKey::Move(i.saturating_sub(1)),
        "down" => MenuKey::Move((i + 1).min(last)),
        "home" => MenuKey::Move(0),
        "end" => MenuKey::Move(last),
        "enter" | "space" => MenuKey::Pick(choices[i]),
        "escape" => MenuKey::Close,
        _ => match key.key_char.as_deref().unwrap_or(&key.key) {
            "@" => MenuKey::Pick(Item::Mention),
            "/" if choices.contains(&Item::Commands) => MenuKey::Pick(Item::Commands),
            _ => return None,
        },
    })
}

pub(in crate::ui) struct AddMenu {
    focus: FocusHandle,
    return_focus: FocusHandle,
    active: Item,
    highlight: bool,
    scroll: ScrollHandle,
    _blur: Subscription,
    _registration: DeferredPopover,
}

impl App {
    fn add_choices(&self) -> Vec<Item> {
        items(
            !self.known_commands().is_empty(),
            self.controller.can_ask_side(),
        )
    }

    pub(super) fn attachment_limit_reached(&self) -> bool {
        self.controller
            .active()
            .map_or(0, |s| s.draft_attachments.len())
            + self.pending_attachments().len()
            >= MAX_DRAFT_ATTACHMENTS
    }

    pub(in crate::ui) fn open_add_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_add_menu(self.draft.read(cx).focus_handle(cx), w, cx);
    }

    fn show_add_menu(&mut self, return_focus: FocusHandle, w: &mut Window, cx: &mut Context<Self>) {
        if self.page.is_some()
            || self.add_menu.is_some()
            || self
                .composer_bounds
                .get()
                .menu(menu_height(&self.add_choices()))
                .is_none()
        {
            return;
        }
        self.approval_picker.close();
        let focus = cx.focus_handle();
        let blur = cx.on_focus_out(&focus, w, |app, _, _, cx| {
            if app.add_menu.take().is_some() {
                cx.notify();
            }
        });
        focus.focus(w, cx);
        self.add_menu = Some(AddMenu {
            focus,
            return_focus,
            active: Item::Files,
            highlight: w.last_input_was_keyboard(),
            scroll: ScrollHandle::new(),
            _blur: blur,
            _registration: GlobalState::register_deferred_popover(cx),
        });
        cx.notify();
    }

    pub(super) fn dismiss_add_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.add_menu.take() {
            menu.return_focus.focus(w, cx);
            cx.notify();
        }
    }

    fn pick_add(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        if self.add_menu.is_none()
            || !self.add_choices().contains(&item)
            || item.disabled(self.attachment_limit_reached())
        {
            return;
        }
        self.dismiss_add_menu(w, cx);
        match item {
            Item::Files => self.pick_attachments(Pick::Files, w, cx),
            Item::Folders => self.pick_attachments(Pick::Folders, w, cx),
            Item::Paths => self.pick_attachments(Pick::References, w, cx),
            Item::Mention => self.begin_suggestion('@', w, cx),
            Item::Commands => self.begin_suggestion('/', w, cx),
            Item::SideChat => {
                self.open_side(None, w, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn attachment_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let open = self.add_menu.is_some();
        let trigger = self.add_anchor.clone();
        div()
            .on_children_prepainted(move |bounds, w, _| {
                if let Some(&button) = bounds.first()
                    && trigger.replace(button) != button
                    && open
                {
                    w.request_animation_frame();
                }
            })
            .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers == Modifiers::default()
                    && matches!(e.keystroke.key.as_str(), "up" | "down")
                {
                    app.show_add_menu(app.add_trigger.clone(), w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(
                Button::new("composer-add")
                    .focus_ring(false)
                    .track_focus(&self.add_trigger)
                    .small()
                    .compact()
                    .ghost()
                    .rounded_full()
                    .size(px(28.))
                    .p_0()
                    .when(open, |b| b.bg(cx.theme().accent))
                    .child(
                        app_icon("icons/hugeicons/add.svg")
                            .size(px(16.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .accessibility_label("添加附件或引用")
                    .tooltip("添加附件或引用")
                    .when(open, |b| {
                        b.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    })
                    .on_click(cx.listener(|app, _, w, cx| {
                        if app.add_menu.is_some() {
                            app.dismiss_add_menu(w, cx);
                        } else {
                            app.show_add_menu(app.add_trigger.clone(), w, cx);
                        }
                    })),
            )
    }

    fn tab_from_add(&mut self, backward: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.add_menu = None;
        self.add_trigger.focus(w, cx);
        if backward {
            w.focus_prev(cx);
        } else {
            w.focus_next(cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn add_menu_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let choices = self.add_choices();
        let Some(menu) = &mut self.add_menu else {
            return;
        };
        match menu_key(&e.keystroke, &choices, menu.active) {
            Some(MenuKey::Close) => {
                self.dismiss_add_menu(w, cx);
            }
            Some(MenuKey::Move(next)) => {
                menu.active = choices[next];
                menu.highlight = true;
                menu.scroll.scroll_to_item(next);
            }
            Some(MenuKey::Pick(item)) => self.pick_add(item, w, cx),
            None => return,
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn add_menu_popup(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.add_menu.as_ref();
        let composer = self.composer_bounds.get();
        let choices = menu.map(|_| self.add_choices());
        let face = menu.zip(choices.as_deref()).and_then(|(menu, choices)| {
            let panel = composer.menu(menu_height(choices))?;
            Some(Face {
                placement: Placement {
                    panel,
                    trigger: self.add_anchor.get(),
                    above: panel.bottom() <= composer.card.top(),
                    wide: true,
                },
                active: (row_top(choices, menu.active), px(28.)),
                highlighted: menu.highlight,
                scroll: menu.scroll.clone(),
            })
        });
        if menu.is_some() && face.is_none() {
            self.dismiss_add_menu(w, cx);
            return None;
        }
        let frame = Frame::sample(
            ("composer-add-motion", self.draft.entity_id()).into(),
            face,
            w,
            cx,
        )?;
        let choices = choices.unwrap_or_else(|| self.add_choices());
        let full = self.attachment_limit_reached();
        let mut list = frame.list("composer-add-list");
        for (i, &item) in choices.iter().enumerate() {
            let (label, icon, shortcut) = item.face();
            let disabled = item.disabled(full);
            let content = div()
                .flex()
                .w_full()
                .min_w_0()
                .h(px(28.))
                .px(px(8.))
                .items_center()
                .gap(px(8.))
                .when(disabled, |d| d.opacity(0.45))
                .child(
                    app_icon(icon)
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::NORMAL)
                        .child(label),
                )
                .when(disabled, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("最多 {MAX_DRAFT_ATTACHMENTS} 个附件")),
                    )
                })
                .when(!shortcut.is_empty(), |d| {
                    d.child(
                        div()
                            .ml_auto()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(cx.theme().muted_foreground)
                            .child(shortcut),
                    )
                });
            let row = if let Some(menu) = menu {
                MenuButton::new(("composer-add-choice", item as usize))
                    .role(accesskit::Role::MenuItem)
                    .tab_stop(false)
                    .focusable(false)
                    .disabled(disabled)
                    .w_full()
                    .when(!disabled, |b| b.cursor_pointer())
                    .accessibility_label(if disabled {
                        format!("{label}，附件已达上限")
                    } else {
                        label.to_owned()
                    })
                    .child(content)
                    .when(menu.active == item, |b| b.aria_active_descendant())
                    .on_hover(cx.listener(move |app, over: &bool, _, cx| {
                        if *over
                            && let Some(menu) = &mut app.add_menu
                            && (menu.active != item || !menu.highlight)
                        {
                            menu.active = item;
                            menu.highlight = true;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |app, _, w, cx| app.pick_add(item, w, cx)))
                    .into_any_element()
            } else {
                content.into_any_element()
            };
            list = list.child(
                div()
                    .when(i > 0 && choices[i - 1].group() != item.group(), |d| {
                        d.mt(px(4.))
                            .border_t(px(0.5))
                            .border_color(cx.theme().sidebar_border)
                            .pt(px(4.))
                    })
                    .child(div().relative().top(frame.row_offset()).child(row)),
            );
        }
        let trigger = self.add_anchor.clone();
        let panel = div()
            .id("composer-add-panel")
            .when_some(menu, |panel, menu| {
                panel
                    .role(accesskit::Role::Menu)
                    .aria_label("添加附件或引用")
                    .track_focus(&menu.focus)
                    .key_context("ComposerAddMenu")
                    .on_action(
                        cx.listener(|app, _: &TabForward, w, cx| app.tab_from_add(false, w, cx)),
                    )
                    .on_action(cx.listener(|app, _: &TabBack, w, cx| app.tab_from_add(true, w, cx)))
                    .capture_key_down(cx.listener(Self::add_menu_key))
                    .on_mouse_down_out(cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                        if !trigger.get().contains(&e.position) && app.add_menu.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|app, over: &bool, _, cx| {
                        if !over
                            && let Some(menu) = &mut app.add_menu
                            && menu.highlight
                        {
                            menu.highlight = false;
                            cx.notify();
                        }
                    }))
            })
            .w_full()
            .child(list);
        Some(frame.popup(panel, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, ComposerBounds, Item, Keystroke, MenuKey, Pixels, items, menu_height, menu_key,
        point, px, size,
    };

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn assert_rect(actual: Bounds<Pixels>, expected: Bounds<Pixels>) {
        for (a, b) in [
            (actual.left(), expected.left()),
            (actual.top(), expected.top()),
            (actual.size.width, expected.size.width),
            (actual.size.height, expected.size.height),
        ] {
            assert!((a - b).abs() < px(0.001), "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn highlight_positions_include_only_the_separators_that_precede_the_row() {
        for commands in [true, false] {
            for side in [true, false] {
                let choices = items(commands, side);
                assert_eq!(super::row_top(&choices, Item::Files), px(4.));
                assert_eq!(super::row_top(&choices, Item::Paths), px(68.5));
                let last = super::row_top(&choices, *choices.last().unwrap());
                assert!((last + px(32.) - menu_height(&choices)).abs() < px(0.001));
            }
        }
    }

    #[test]
    fn menu_follows_the_card_in_a_split_pane_as_the_draft_grows() {
        let frame = rect(420., 50., 360., 620.);
        let height = menu_height(&items(true, true));
        for (y, h) in [(530., 100.), (425., 205.)] {
            let composer = ComposerBounds {
                card: rect(436., y, 328., h),
                frame,
            };
            assert_rect(
                composer.menu(height).unwrap(),
                rect(436., y - 6. - 193., 328., 193.),
            );
        }
    }

    #[test]
    fn wide_menu_prefers_a_few_rows_above_even_if_there_is_more_room_below() {
        let frame = rect(0., 0., 360., 620.);
        let above = ComposerBounds {
            card: rect(-12., 175., 390., 120.),
            frame,
        };
        assert_rect(above.menu(px(217.)).unwrap(), rect(8., 8., 344., 161.));
        let below = ComposerBounds {
            card: rect(30., 172., 330., 120.),
            frame,
        };
        assert_rect(below.menu(px(217.)).unwrap(), rect(22., 300., 330., 217.));
        // A shorter list fits in full, even though less than 160 is available above.
        assert_rect(below.menu(px(140.)).unwrap(), rect(22., 26., 330., 140.));
    }

    #[test]
    fn short_panes_limit_scroll_height_and_offscreen_cards_cannot_open_a_menu() {
        let frame = rect(40., 30., 320., 230.);
        let bounds = |card| ComposerBounds { card, frame }.menu(px(217.));
        assert_rect(
            bounds(rect(50., 145., 300., 70.)).unwrap(),
            rect(50., 38., 300., 101.),
        );
        assert_rect(
            bounds(rect(50., 70., 300., 80.)).unwrap(),
            rect(50., 158., 300., 94.),
        );
        assert!(bounds(rect(50., 30., 300., 230.)).is_none());
        assert!(bounds(rect(380., 60., 280., 100.)).is_none());
        assert!(ComposerBounds::default().menu(px(217.)).is_none());
    }

    #[test]
    fn a_full_draft_still_allows_references_commands_and_side_chat() {
        assert_eq!(
            items(false, false),
            vec![Item::Files, Item::Folders, Item::Paths, Item::Mention]
        );
        for commands in [false, true] {
            for side in [false, true] {
                let choices = items(commands, side);
                assert_eq!(choices.contains(&Item::Commands), commands);
                assert_eq!(choices.contains(&Item::SideChat), side);
                assert_eq!(
                    choices
                        .iter()
                        .copied()
                        .filter(|i| i.disabled(true))
                        .collect::<Vec<_>>(),
                    vec![Item::Files, Item::Folders]
                );
                assert!(choices.iter().all(|i| !i.disabled(false)));
            }
        }
    }

    #[test]
    fn keyboard_moves_stop_at_either_end_and_shortcuts_respect_the_available_actions() {
        let choices = items(true, false);
        let key = |s: &str| Keystroke {
            key: s.into(),
            ..Default::default()
        };
        let press = |s, active| menu_key(&key(s), &choices, active);
        assert_eq!(press("up", Item::Files), Some(MenuKey::Move(0)));
        assert_eq!(press("down", Item::Commands), Some(MenuKey::Move(4)));
        assert_eq!(press("end", Item::Files), Some(MenuKey::Move(4)));
        assert_eq!(press("home", Item::Mention), Some(MenuKey::Move(0)));
        assert_eq!(press("down", Item::Paths), Some(MenuKey::Move(3)));
        assert_eq!(
            press("enter", Item::Mention),
            Some(MenuKey::Pick(Item::Mention))
        );
        assert_eq!(
            press("space", Item::Folders),
            Some(MenuKey::Pick(Item::Folders))
        );
        assert_eq!(press("escape", Item::Files), Some(MenuKey::Close));
        assert_eq!(press("/", Item::Files), Some(MenuKey::Pick(Item::Commands)));
        let mut at = key("2");
        at.modifiers.shift = true;
        at.key_char = Some("@".into());
        assert_eq!(
            menu_key(&at, &choices, Item::Files),
            Some(MenuKey::Pick(Item::Mention))
        );
        at.modifiers.platform = true;
        assert!(menu_key(&at, &choices, Item::Files).is_none());
        assert!(menu_key(&key("/"), &items(false, false), Item::Files).is_none());
    }
}
