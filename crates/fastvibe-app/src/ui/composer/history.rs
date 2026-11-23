//! Browse sent prompts in the editor without replacing the saved draft.
use super::*;
use fastvibe_app::presentation::outline::{OutlineEntry, OutlineId};
use fastvibe_core::harness::model::ContentBlock;
use gpui_kit::{
    base::input::{BufferPoint, RopeExt},
    component::input::{Escape, MoveDown, MoveUp},
};

pub(in crate::ui) struct InputHistory {
    id: OutlineId,
    draft: String,
    saved: String,
}

impl InputHistory {
    pub(in crate::ui) fn refresh_draft(&mut self, saved: &str) {
        // A peer can save a newer draft while this pane previews a sent message.
        if self.saved != saved {
            self.draft = saved.to_owned();
            self.saved = saved.to_owned();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Older,
    Newer,
    Leave,
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Prompt(usize),
    Keep,
    Draft,
}

fn target(active: Option<usize>, count: usize, dir: Direction) -> Option<Target> {
    use Direction::*;
    match (dir, active) {
        (Older, Some(0)) => Some(Target::Keep),
        (Older, i) => i.unwrap_or(count).checked_sub(1).map(Target::Prompt),
        (Newer, Some(i)) if i + 1 < count => Some(Target::Prompt(i + 1)),
        (Leave | Newer, Some(_)) => Some(Target::Draft),
        _ => None,
    }
}

fn at_edge(dir: Direction, row: usize, rows: usize, collapsed: bool) -> bool {
    dir == Direction::Leave
        || collapsed
            && if dir == Direction::Older {
                row == 0
            } else {
                row == rows.saturating_sub(1)
            }
}

impl App {
    fn sent_prompts(&self) -> impl Iterator<Item = &OutlineEntry> {
        self.navigator.prompts().iter().filter(|p| p.recallable)
    }

    pub(super) fn history_header(&self, cx: &Context<Self>) -> Option<Div> {
        let id = &self.input_history.as_ref()?.id;
        let index = self.sent_prompts().position(|p| &p.id == id)?;
        Some(
            div()
                .px(px(4.))
                .pb(px(2.))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "输入历史 {}/{}",
                    index + 1,
                    self.sent_prompts().count()
                )),
        )
    }

    pub(super) fn history_controls(&self, editor: Div, cx: &Context<Self>) -> Div {
        editor
            .capture_action(
                cx.listener(|app, _: &MoveUp, w, cx| app.browse_history(Direction::Older, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &MoveDown, w, cx| app.browse_history(Direction::Newer, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &Escape, w, cx| app.browse_history(Direction::Leave, w, cx)),
            )
    }

    fn browse_history(&mut self, dir: Direction, w: &mut Window, cx: &mut Context<Self>) {
        if !self.try_history(dir, w, cx) {
            cx.propagate();
        } else {
            w.prevent_default();
            cx.stop_propagation();
        }
    }

    fn try_history(&mut self, dir: Direction, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if (dir != Direction::Older && self.input_history.is_none())
            || w.modifiers() != Modifiers::default()
            || !self.draft.read(cx).focus_handle(cx).is_focused(w)
        {
            return false;
        }
        let edge = self.draft.update(cx, |d, cx| {
            let p = d.text().offset_to_point(d.cursor());
            let display = d.display_map();
            let row = display
                .buffer_pos_to_display_pos(BufferPoint::new(p.row, p.column))
                .row;
            at_edge(
                dir,
                row,
                display.display_row_count(),
                d.selected_range().is_empty(),
            ) && d.marked_text_range(w, cx).is_none()
        });
        if !edge {
            return false;
        }
        let active = self
            .input_history
            .as_ref()
            .and_then(|h| self.sent_prompts().position(|p| p.id == h.id));
        let next = if self.input_history.is_some() && active.is_none() {
            Some(Target::Draft)
        } else {
            target(active, self.sent_prompts().count(), dir)
        };
        let text = match next {
            None => return false,
            Some(Target::Keep) => return true,
            Some(Target::Draft) => self.input_history.take().unwrap().draft,
            Some(Target::Prompt(i)) => {
                let Some(entry) = self.sent_prompts().nth(i) else {
                    return false;
                };
                let Some(message) = self
                    .controller
                    .view
                    .as_ref()
                    .and_then(|v| v.runs.iter().find(|r| r.run_id == entry.id.run_id))
                    .and_then(|r| r.view.messages.get(entry.message_index))
                else {
                    return false;
                };
                let text = message
                    .value
                    .blocks
                    .iter()
                    .filter_map(|part| match part {
                        ContentBlock::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let id = entry.id.clone();
                if let Some(h) = &mut self.input_history {
                    h.id = id;
                } else {
                    self.input_history = Some(InputHistory {
                        id,
                        draft: self.draft.read(cx).value().to_string(),
                        saved: self
                            .controller
                            .active()
                            .map(|s| s.draft.clone())
                            .unwrap_or_default(),
                    });
                }
                text
            }
        };
        let end = text.len();
        let content = self.restored_input(text);
        self.draft.update(cx, |d, cx| {
            d.set_value(content, w, cx);
            d.set_selected_range(end..end, cx);
        });
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Direction, InputHistory, OutlineId, Target, at_edge, target};

    #[test]
    fn preview_restores_the_unsaved_editor_unless_another_pane_changes_the_saved_draft() {
        use fastvibe_core::{
            Role,
            harness::{
                RunState,
                model::{MessageView, Scoped},
            },
        };
        let id = OutlineId::of(
            uuid::Uuid::nil(),
            &Scoped {
                scope: Default::default(),
                value: MessageView {
                    id: "mine".into(),
                    role: Role::User,
                    blocks: vec![],
                    phase: None,
                    state: RunState::Completed,
                    final_: true,
                },
            },
        );
        let mut h = InputHistory {
            id,
            draft: "still typing".into(),
            saved: "previous save".into(),
        };
        h.refresh_draft("previous save");
        assert_eq!(h.draft, "still typing");
        h.refresh_draft("changed in another pane");
        assert_eq!(h.draft, "changed in another pane");
    }

    #[test]
    fn history_visits_sent_prompts_and_restores_after_newest() {
        assert_eq!(target(None, 2, Direction::Older), Some(Target::Prompt(1)));
        assert_eq!(
            target(Some(1), 2, Direction::Older),
            Some(Target::Prompt(0))
        );
        assert_eq!(target(Some(0), 2, Direction::Older), Some(Target::Keep));
        assert_eq!(
            target(Some(0), 2, Direction::Newer),
            Some(Target::Prompt(1))
        );
        assert_eq!(target(Some(1), 2, Direction::Newer), Some(Target::Draft));
        assert_eq!(target(Some(0), 2, Direction::Leave), Some(Target::Draft));
        assert_eq!(target(None, 2, Direction::Newer), None);
        assert_eq!(target(None, 0, Direction::Older), None);
    }

    #[test]
    fn history_arrows_respect_wrapped_lines_and_selections() {
        assert!(at_edge(Direction::Older, 0, 3, true));
        assert!(at_edge(Direction::Newer, 2, 3, true));
        for direction in [Direction::Older, Direction::Newer] {
            assert!(!at_edge(direction, 1, 3, true));
            assert!(!at_edge(direction, 0, 1, false));
        }
    }
}
