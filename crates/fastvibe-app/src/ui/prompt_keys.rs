//! Capture submission only at a conversation textarea. Completion lists outside
//! this wrapper get their normal first chance at Enter; newlines remain native.
use super::*;
use gpui_kit::component::input::Enter;

const PROMPT_FIELD: &str = "ConversationPrompt";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Prompt {
    Main,
    Passage,
    Side,
}

pub(super) fn bind_keys(cx: &mut gpui_kit::App) {
    let chord = if cx.platform_info().is_mac() {
        "cmd-shift-enter"
    } else {
        "ctrl-shift-enter"
    };
    cx.bind_keys([KeyBinding::new(
        chord,
        Enter {
            secondary: true,
            shift: true,
        },
        Some(PROMPT_FIELD),
    )]);
}

impl App {
    pub(super) fn prompt_editor(
        &self,
        input: &Entity<TextareaState>,
        target: Prompt,
        cx: &Context<Self>,
    ) -> Div {
        let input = input.clone();
        div().key_context(PROMPT_FIELD).capture_action(cx.listener(
            move |app, action: &Enter, w, cx| {
                if !input.read(cx).focus_handle(cx).is_focused(w) {
                    cx.propagate();
                    return;
                }
                if input.update(cx, |d, cx| d.marked_text_range(w, cx).is_some()) {
                    // The input method owns this confirmation. Do not dispatch a prompt.
                    cx.propagate();
                    return;
                }
                if target == Prompt::Main
                    && !action.shift
                    && !app.composer_has_input(cx)
                    && app.press_waiting(interactions::CardKey::enter(action.secondary), w, cx)
                {
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let intent = app.controller.send_key().intent(
                    action.secondary,
                    action.shift,
                    target == Prompt::Main && app.can_steer(),
                );
                match (target, intent) {
                    (_, EnterIntent::Newline) => {
                        cx.propagate();
                        return;
                    }
                    (Prompt::Main, EnterIntent::Steer) => app.steer_draft(w, cx),
                    (Prompt::Main, EnterIntent::Send) => app.submit(w, cx),
                    (Prompt::Passage, _) => app.send_passage(w, cx),
                    (Prompt::Side, _) => app.submit_side_editor(w, cx),
                }
                w.prevent_default();
                cx.stop_propagation();
            },
        ))
    }

    pub(super) fn composer_has_input(&self, cx: &Context<Self>) -> bool {
        !self.draft.read(cx).value().is_empty()
            || self.has_draft_attachments()
            || self.imports_pending()
    }
}
