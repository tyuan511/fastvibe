//! Turn-level actions use the same projected rows and scope as the visible reply.
use super::*;

pub fn reply_text(rows: &[DisplayRow], run: Uuid, view: &ViewState) -> String {
    reply_parts(rows, run, view)
        .into_iter()
        .map(|parts| {
            display_message_blocks(view, parts)
                .into_iter()
                .filter_map(|block| {
                    let ContentBlock::Text { text, .. } = block else {
                        return None;
                    };
                    Some(file_refs::citations(&text, false).into_owned())
                })
                .collect::<Vec<_>>()
                .join("\n\n")
                .trim()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn reply_time(rows: &[DisplayRow], run: Uuid, view: &ViewState) -> Option<u64> {
    let parts = *reply_parts(rows, run, view).last()?;
    let part = parts.last()?;
    view.message_times.get(&part.message).copied()
}

fn reply_parts<'a>(rows: &'a [DisplayRow], run: Uuid, view: &ViewState) -> Vec<&'a [MessagePart]> {
    let mut all = Vec::new();
    let mut final_answer = Vec::new();
    let mut after_work = 0;
    for row in rows.iter().filter(|row| row.run_id() == run) {
        match row {
            DisplayRow::Message { parts, .. }
                if view.messages[parts[0].message].value.role == Role::Assistant =>
            {
                let has_text = parts.iter().any(|part| {
                    matches!(
                        &view.messages[part.message].value.blocks[part.block],
                        ContentBlock::Text { text, .. } if !text.trim().is_empty()
                    )
                });
                if has_text {
                    let message = &view.messages[parts[0].message];
                    if message.value.phase == Some(MessagePhase::FinalAnswer)
                        && message.scope.is_root(view.remote_session_id.as_deref())
                    {
                        final_answer.push(parts.as_slice());
                    }
                    all.push(parts.as_slice());
                }
            }
            DisplayRow::StepGroup { .. } | DisplayRow::Compaction { .. } => after_work = all.len(),
            DisplayRow::Interaction { index, .. }
                if matches!(&view.interactions[*index].value.body, InteractionBody::Permission { tool, input, .. }
                    if submitted_plan(tool.as_deref(), input.as_ref()).is_none()) =>
            {
                after_work = all.len();
            }
            _ => {}
        }
    }
    if !final_answer.is_empty() {
        final_answer
    } else if after_work < all.len() {
        all.split_off(after_work)
    } else {
        all
    }
}

pub fn writing_row(rows: &[DisplayRow], run: Uuid, view: &ViewState) -> Option<usize> {
    if view.pending_retry.is_some()
        || !matches!(view.state, Some(RunState::Starting | RunState::Running))
    {
        return None;
    }
    let index = rows
        .iter()
        .rposition(|r| r.run_id() == run && !matches!(r, DisplayRow::Notice { .. }))?;
    let DisplayRow::Message { parts, .. } = &rows[index] else {
        return None;
    };
    let message = &view.messages.get(parts.last()?.message)?.value;
    (message.role == Role::Assistant && !message.final_ && message.state.is_active())
        .then_some(index)
}

pub(super) fn root_usage(
    run: &fastvibe_core::repository::RunView,
) -> impl Iterator<Item = &Scoped<UsageView>> {
    run.view.usage.iter().rev().filter(|u| {
        u.scope.is_root(run.view.remote_session_id.as_deref())
            && u.value.is_model_usage(run.harness.key())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastvibe_core::harness::HarnessId;

    #[test]
    fn cancelling_after_a_followup_keeps_the_turn_ending_beside_its_reply_actions() {
        let id = Uuid::new_v4();
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let mut run = RunView {
                run_id: id,
                harness,
                directory: None,
                started_ms: None,
                assistant_ms: None,
                finished_ms: None,
                requested_model: "default".into(),
                view: ViewState {
                    state: Some(RunState::Stopped),
                    ..Default::default()
                },
            };
            let mut events = Vec::new();
            for (index, (key, role, text)) in [
                ("user", Role::User, "hello"),
                ("answer", Role::Assistant, "Hi!"),
                ("fastvibe-steer:followup", Role::User, "go on"),
            ]
            .into_iter()
            .enumerate()
            {
                run.view.messages.push(Scoped {
                    scope: Scope::default(),
                    value: MessageView {
                        id: key.into(),
                        role,
                        blocks: vec![ContentBlock::text(text)],
                        state: RunState::Completed,
                        final_: true,
                        phase: None,
                    },
                });
                events.push(TimelineEntry {
                    run_id: id,
                    kind: RowKind::Message,
                    index,
                });
                let rows = project_turn(&run, events.iter().collect());
                assert!(rows[0].is_turn_prompt(&run.view));
                if index == 0 {
                    assert_eq!(rows.len(), 1); // The lone prompt owns its tag.
                } else {
                    assert!(matches!(rows.last(), Some(DisplayRow::Stopped { .. })));
                    assert!(!rows[index].is_turn_prompt(&run.view));
                    assert_eq!(reply_text(&rows, id, &run.view), "Hi!");
                }
            }
        }
    }

    #[test]
    fn reply_copy_joins_markdown_after_work_or_uses_all_text_when_work_is_last() {
        let run = Uuid::new_v4();
        let mut view = ViewState::default();
        for (i, text) in [" commentary ", " **answer** ", " more "]
            .iter()
            .enumerate()
        {
            view.messages.push(Scoped {
                scope: Scope::default(),
                value: MessageView {
                    phase: None,
                    id: i.to_string(),
                    role: Role::Assistant,
                    blocks: vec![ContentBlock::text(*text)],
                    state: RunState::Completed,
                    final_: true,
                },
            });
        }
        let row = |i| DisplayRow::Message {
            run_id: run,
            parts: vec![MessagePart {
                message: i,
                block: 0,
            }],
        };
        let step = DisplayRow::StepGroup {
            run_id: run,
            items: vec![],
        };
        let mut rows = vec![row(0), step.clone(), row(1), row(2)];
        assert_eq!(reply_text(&rows, run, &view), "**answer**\n\nmore");
        let mut request = Interaction {
            id: "approval".into(),
            title: "Read file".into(),
            body: InteractionBody::Permission {
                tool: Some("Read".into()),
                call: None,
                files: vec![],
                input: None,
                description: None,
                choices: vec![],
            },
            state: InteractionState::Resolved,
            followup: None,
            reply: None,
        };
        view.apply(&NormalizedEvent::root(Change::Interaction(request.clone())));
        rows[1] = DisplayRow::Interaction {
            run_id: run,
            index: 0,
            tool: None,
        };
        assert_eq!(reply_text(&rows, run, &view), "**answer**\n\nmore");
        request.body = InteractionBody::Questions(vec![]);
        view.apply(&NormalizedEvent::root(Change::Interaction(request)));
        assert_eq!(
            reply_text(&rows, run, &view),
            "commentary\n\n**answer**\n\nmore"
        );
        rows.push(step);
        assert_eq!(
            reply_text(&rows, run, &view),
            "commentary\n\n**answer**\n\nmore"
        );
    }

    #[test]
    fn reply_clock_uses_the_same_answer_as_copy() {
        let run = Uuid::new_v4();
        let mut view = ViewState::default();
        for (index, (text, phase)) in [
            ("Working", Some(MessagePhase::Commentary)),
            ("Answer", Some(MessagePhase::FinalAnswer)),
            ("Late status", Some(MessagePhase::Commentary)),
        ]
        .into_iter()
        .enumerate()
        {
            view.messages.push(Scoped {
                scope: Scope::default(),
                value: MessageView {
                    phase,
                    id: index.to_string(),
                    role: Role::Assistant,
                    blocks: vec![ContentBlock::text(text)],
                    state: RunState::Completed,
                    final_: true,
                },
            });
            view.message_times.insert(index, 10 * (index as u64 + 1));
        }
        let rows: Vec<_> = (0..3)
            .map(|message| DisplayRow::Message {
                run_id: run,
                parts: vec![MessagePart { message, block: 0 }],
            })
            .collect();
        assert_eq!(reply_text(&rows, run, &view), "Answer");
        assert_eq!(reply_time(&rows, run, &view), Some(20));
        view.message_times.remove(&1);
        assert_eq!(reply_time(&rows, run, &view), None);
    }

    #[test]
    fn writing_label_follows_only_the_last_streaming_reply_of_an_active_turn() {
        let run = Uuid::new_v4();
        let mut state = ViewState {
            state: Some(RunState::Running),
            ..Default::default()
        };
        state.apply(&NormalizedEvent::root(Change::TextDelta {
            id: "reply".into(),
            role: Role::Assistant,
            kind: fastvibe_core::harness::ContentKind::Text,
            text: "Hi".into(),
        }));
        let mut rows = vec![
            DisplayRow::Message {
                run_id: run,
                parts: vec![MessagePart {
                    message: 0,
                    block: 0,
                }],
            },
            DisplayRow::Notice {
                run_id: run,
                index: 0,
            },
        ];
        assert_eq!(writing_row(&rows, run, &state), Some(0));
        assert_eq!(writing_row(&rows, Uuid::new_v4(), &state), None);
        rows.push(DisplayRow::Plan {
            run_id: run,
            source: ProposalSource::Plan(0),
        });
        assert_eq!(writing_row(&rows, run, &state), None);
        rows.pop();
        rows.push(DisplayRow::StepGroup {
            run_id: run,
            items: vec![],
        });
        assert_eq!(writing_row(&rows, run, &state), None);
        rows.pop();
        for status in [
            RunState::Waiting,
            RunState::Completed,
            RunState::Stopped,
            RunState::Interrupted,
            RunState::Failed,
        ] {
            state.state = Some(status);
            assert_eq!(writing_row(&rows, run, &state), None);
        }
        state.state = Some(RunState::Running);
        state.messages[0].value.final_ = true;
        assert_eq!(writing_row(&rows, run, &state), None);
    }
}
