//! One-key actions use the same question state and dispatch path as their buttons.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum CardKey {
    Escape,
    Enter,
    Confirm,
    Option(usize),
}
impl CardKey {
    pub(in crate::ui) fn from_stroke(k: &Keystroke) -> Option<Self> {
        match k.key.as_str() {
            "enter" if !k.modifiers.modified() => Some(Self::Enter),
            "enter" if shortcuts::primary(k) && !k.modifiers.shift => Some(Self::Confirm),
            "escape" if !k.modifiers.modified() => Some(Self::Escape),
            digit if !k.modifiers.modified() => digit
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=9).contains(n))
                .map(|n| Self::Option(n - 1)),
            _ => None,
        }
    }
    pub(in crate::ui) fn enter(modified: bool) -> Self {
        if modified { Self::Confirm } else { Self::Enter }
    }
}

impl App {
    pub(in crate::ui) fn first_waiting(&self) -> Option<(usize, Uuid, &Interaction)> {
        fastvibe_app::presentation::first_waiting_row(
            &self.display_rows,
            self.controller.view.as_ref()?,
        )
    }

    pub(in crate::ui) fn press_waiting(
        &mut self,
        key: CardKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((row, run_id, request)) = self.first_waiting() else {
            return false;
        };
        let request = request.clone();
        if !self.press_card(run_id, &request, key, w, cx) {
            return false;
        }
        self.scroller
            .update(cx, |list, cx| list.scroll_to_item(row, cx));
        true
    }

    pub(super) fn press_card(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        key: CardKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_answer(run_id, request) {
            return true;
        }
        let form_key = (run_id, request.id.clone());
        self.ensure_form(run_id, request, w, cx);
        match (&request.body, key) {
            (
                InteractionBody::Permission { choices, .. } | InteractionBody::Dialog { choices },
                _,
            ) => {
                let tone = match key {
                    CardKey::Enter | CardKey::Confirm => ChoiceTone::Approve,
                    CardKey::Escape => ChoiceTone::Danger,
                    CardKey::Option(_) => return false,
                };
                let build_choice = (tone == ChoiceTone::Approve)
                    .then(|| self.selected_build_choice(run_id, request))
                    .flatten()
                    .map(|(_, choice)| choice);
                let Some(choice) =
                    build_choice.or_else(|| choices.iter().find(|c| choice_tone(c) == tone))
                else {
                    return false;
                };
                if choice.id == "deny" && request.can_revise_plan() {
                    self.return_plan(run_id, request, false, w, cx);
                    return true;
                }
                self.send_response(
                    run_id,
                    request,
                    InteractionResponse::Choice(choice.id.clone()),
                    w,
                    cx,
                );
            }
            (InteractionBody::Questions(questions), CardKey::Option(index)) => {
                let form = &self.forms[&form_key];
                let Some(q) = questions.get(form.active_question) else {
                    return false;
                };
                if let Some(choice) = q.options.get(index) {
                    self.toggle_question_option(&form_key, q, &choice.id, w, cx);
                } else if index == q.options.len() && form.inputs.contains_key(&q.id) {
                    self.choose_own_answer(&form_key, q, w, cx);
                } else {
                    return false;
                }
            }
            (InteractionBody::Questions(_), CardKey::Enter | CardKey::Confirm) => {
                self.advance_question(run_id, request, w, cx)
            }
            (
                InteractionBody::Form {
                    supported: true, ..
                },
                CardKey::Confirm,
            ) => self.submit_form(run_id, request, w, cx),
            (InteractionBody::Form { .. }, CardKey::Escape) => self.send_response(
                run_id,
                request,
                InteractionResponse::Choice("decline".into()),
                w,
                cx,
            ),
            _ => return false,
        }
        true
    }
}
