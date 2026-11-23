use super::*;
use crate::ui::shortcuts::primary;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::{dialog::DialogEntrance, window_paddings};

pub(in crate::ui) struct SettingsModal {
    owner: WeakEntity<App>,
    navigation: [FocusHandle; SettingsSection::ALL.len()],
    _changes: Subscription,
}

impl SettingsModal {
    fn new(owner: &Entity<App>, cx: &mut Context<Self>) -> Self {
        Self {
            owner: owner.downgrade(),
            navigation: std::array::from_fn(|_| cx.focus_handle()),
            _changes: cx.observe(owner, |_, _, cx| cx.notify()),
        }
    }

    fn focus_for(&self, section: SettingsSection) -> FocusHandle {
        self.navigation[section as usize].clone()
    }
}

fn modal_size(w: &Window) -> Size<Pixels> {
    let edges = window_paddings(w);
    let view = w.viewport_size();
    size(
        (view.width - edges.left - edges.right - px(64.)).clamp(px(0.), px(1060.)),
        (view.height - edges.top - edges.bottom - px(112.)).max(px(0.)),
    )
}

impl Render for SettingsModal {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = modal_size(w).width;
        let page = self
            .owner
            .update(cx, |app, cx| app.settings_page(width, &self.navigation, cx));
        div()
            .id("settings-modal")
            .aria_label("设置")
            .relative()
            .size_full()
            .text_size(px(13.))
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|modal, event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                if key.key != "f"
                    || !primary(key)
                    || key.modifiers.shift
                    || w.context_stack()
                        .iter()
                        .any(|context| context.contains("PopupMenu"))
                {
                    return;
                }
                if modal
                    .owner
                    .update(cx, |app, cx| app.focus_settings_search(w, cx))
                    .unwrap_or(false)
                {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .children(page.ok())
            .child(
                div().absolute().top(px(12.)).right(px(12.)).child(
                    Button::new("close-settings")
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .compact()
                        .size(px(28.))
                        .p_0()
                        .icon(app_icon("icons/hugeicons/close.svg").size(px(16.)))
                        .accessibility_label("关闭设置")
                        .tooltip("关闭设置")
                        .on_click(cx.listener(|modal, _, w, cx| {
                            let id = cx.entity_id();
                            let _ = modal.owner.update(cx, |app, _| app.settings_closed(id));
                            w.close_dialog(cx);
                        })),
                ),
            )
    }
}

impl App {
    pub(in crate::ui) fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(self.workspace.settings, w, cx);
    }

    pub(in crate::ui) fn show_settings(
        &mut self,
        section: SettingsSection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.settings = section;
        self.prepare_settings_search(w, cx);
        if w.has_active_dialog(cx)
            && let Some(modal) = self
                .workspace
                .settings_modal
                .as_ref()
                .and_then(WeakEntity::upgrade)
        {
            modal.read(cx).focus_for(section).focus(w, cx);
            return;
        }

        let owner = cx.entity();
        let modal = cx.new(|cx| SettingsModal::new(&owner, cx));
        let focus = modal.read(cx).focus_for(section);
        let id = modal.entity_id();
        self.workspace.settings_modal = Some(modal.downgrade());
        let owner = owner.downgrade();
        w.open_dialog(cx, move |dialog, w, _| {
            let size = modal_size(w);
            let modal = modal.clone();
            let owner = owner.clone();
            dialog
                .margin_top(px(56.))
                .width(size.width)
                .h(size.height)
                .rounded(px(16.))
                .p_0()
                .overflow_hidden()
                .entrance(DialogEntrance::FadeSlide)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = owner.update(cx, |app, _| app.settings_closed(id));
                })
                .content(move |content, _, _| {
                    content.min_h_0().overflow_hidden().child(modal.clone())
                })
        });
        w.defer(cx, move |w, cx| focus.focus(w, cx));
    }

    fn settings_closed(&mut self, id: EntityId) {
        if self
            .workspace
            .settings_modal
            .as_ref()
            .is_some_and(|modal| modal.entity_id() == id)
        {
            self.workspace.settings_modal = None;
        }
    }

    pub(super) fn focus_settings_section(&self, w: &mut Window, cx: &mut gpui_kit::App) {
        if let Some(modal) = self
            .workspace
            .settings_modal
            .as_ref()
            .and_then(WeakEntity::upgrade)
        {
            modal
                .read(cx)
                .focus_for(self.workspace.settings)
                .focus(w, cx);
        }
    }
}
