use crate::session::Role;
// Provider-specific decoders end here; consumers use only model::NormalizedEvent.
mod claude;
pub(super) use claude::claude_files;
mod codex;
mod content;
mod read_result;
pub(crate) use read_result::ReadResult;
mod thoughts;
use super::protocol::ProtocolEvent;
use super::{model::*, *};
use content::*;
pub(crate) use thoughts::CodexThoughts;

#[derive(Default)]
pub(crate) struct Projector {
    state: ViewState,
    thoughts: Option<CodexThoughts>,
}
impl Projector {
    pub(crate) fn from_state(state: ViewState) -> Self {
        Self {
            state,
            ..Default::default()
        }
    }

    /// Standalone SDK events use the same reducer as native parser snapshots.
    /// Native parser streams already emit a scoped normalized counterpart.
    pub(crate) fn standalone(&mut self, event: &AgentEvent) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let scope = Scope::default();
        match event {
            AgentEvent::Normalized(e) => self.state.apply(e),
            AgentEvent::Content {
                key,
                kind,
                text,
                append,
                state,
                ..
            } => self.common(
                &scope,
                &AgentEvent::MessageUpsert {
                    key: key.clone(),
                    role: if *kind == ContentKind::Tool {
                        Role::Tool
                    } else {
                        Role::Assistant
                    },
                    kind: *kind,
                    text: text.clone(),
                    append: *append,
                    final_: state.is_terminal(),
                    state: *state,
                },
                &mut out,
            ),
            AgentEvent::Usage {
                input_tokens,
                output_tokens,
                reasoning_tokens,
                cost,
            } => self.push(
                &scope,
                Change::Usage(UsageView {
                    id: "turn".into(),
                    scope: UsageScope::Turn,
                    model: None,
                    tokens: TokenUsage {
                        input: *input_tokens,
                        output: *output_tokens,
                        reasoning: *reasoning_tokens,
                        ..Default::default()
                    },
                    cost_usd: *cost,
                    context_window: None,
                    max_output_tokens: None,
                    duration_ms: None,
                }),
                &mut out,
            ),
            AgentEvent::Compaction { summary } => self.push(
                &scope,
                Change::Compaction(CompactionView {
                    state: TaskState::Completed,
                    trigger: None,
                    before_tokens: None,
                    after_tokens: None,
                    duration_ms: None,
                    summary: summary.clone(),
                    error: None,
                }),
                &mut out,
            ),
            _ => self.common(&scope, event, &mut out),
        }
        out
    }
    fn push(&mut self, scope: &Scope, change: Change, out: &mut Vec<AgentEvent>) {
        let mut event = NormalizedEvent {
            scope: scope.clone(),
            change,
        };
        if let Some(thoughts) = &mut self.thoughts {
            if !thoughts.normalize(&mut event) {
                return;
            }
            if let Change::TextDelta {
                id,
                kind: ContentKind::Thinking,
                ..
            } = &event.change
            {
                self.close_thoughts(scope, Some(id), out);
            }
        }
        self.state.apply(&event);
        out.push(AgentEvent::Normalized(Box::new(event)));
    }
    fn tool(&self, s: &Scope, id: &str) -> ToolView {
        self.state
            .tools
            .iter()
            .find(|t| t.scope.same_owner(s) && t.value.id == id)
            .map(|t| t.value.clone())
            .unwrap_or_else(|| ToolView::new(id.into()))
    }
    fn task(&self, s: &Scope, id: &str) -> TaskView {
        self.state
            .tasks
            .iter()
            .find(|t| t.scope.same_owner(s) && t.value.id == id)
            .map(|t| t.value.clone())
            .unwrap_or_else(|| TaskView::new(id.into()))
    }
    fn plan(&self, s: &Scope, id: &str) -> PlanView {
        self.state
            .plans
            .iter()
            .find(|v| v.scope.same_owner(s) && v.value.id == id)
            .map(|v| v.value.clone())
            .unwrap_or_else(|| PlanView {
                id: id.into(),
                ..Default::default()
            })
    }
    pub fn project_codex(
        &mut self,
        wire: &ProtocolEvent,
        legacy: &[AgentEvent],
    ) -> Vec<AgentEvent> {
        let mut out = vec![];
        let s = &wire.scope;
        let item = &wire.payload["params"]["item"];
        let thought_done = wire.name == "item/completed" && item["type"] == "reasoning";
        let thoughts = self.thoughts.get_or_insert_with(Default::default);
        if thought_done {
            let count = item["summary"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|text| text.as_str().is_some_and(|s| !s.is_empty()))
                .count();
            thoughts.begin_snapshot(s, count);
        }
        if matches!(wire.name.as_str(), "item/started" | "item/completed")
            && item["type"] == "agentMessage"
            && wire.payload.get("id").is_none()
        {
            self.codex_message(wire, false, &mut out);
            return out;
        }
        for e in legacy {
            self.common(s, e, &mut out);
        }
        if matches!(wire.name.as_str(), "item/started" | "item/completed")
            && let Some(id) = item["id"].as_str()
        {
            // The native item below publishes the same step with its typed arguments and
            // content. Do not briefly show its serialized compatibility payload in live UI.
            out.retain(|e| !matches!(e, AgentEvent::Normalized(n) if matches!(&n.change, Change::Tool(t) if t.id == id)));
        }
        if thought_done {
            self.close_thoughts(s, None, &mut out);
        } else {
            self.codex(wire, &mut out);
        }
        out
    }

    pub fn project_claude(
        &mut self,
        wire: &ProtocolEvent,
        legacy: &[AgentEvent],
        first_block: usize,
    ) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        for e in legacy {
            self.common(&wire.scope, e, &mut out);
        }
        if matches!(wire.name.as_str(), "assistant" | "user") {
            // Seed the tool state and metadata, then emit rich blocks in content order.
            out.retain(|e| {
                !matches!(e, AgentEvent::Normalized(e)
                if matches!(e.change, Change::Message(_) | Change::Tool(_)))
            });
            let mut blocks = Vec::new();
            self.claude(wire, first_block, &mut blocks);
            blocks.append(&mut out);
            return blocks;
        }
        self.claude(wire, first_block, &mut out);
        out
    }
    pub fn common(&mut self, s: &Scope, e: &AgentEvent, out: &mut Vec<AgentEvent>) {
        match e {
            AgentEvent::MessageUpsert {
                key,
                role,
                kind,
                text,
                append,
                final_,
                state,
            } => {
                if *append {
                    self.push(
                        s,
                        Change::TextDelta {
                            id: key.clone(),
                            role: *role,
                            kind: *kind,
                            text: text.clone(),
                        },
                        out,
                    );
                } else {
                    let mut blocks = vec![if *kind == ContentKind::Thinking {
                        ContentBlock::Thinking {
                            text: text.clone(),
                            signature: None,
                        }
                    } else {
                        ContentBlock::text(text)
                    }];
                    // Keep metadata accumulated while streaming when the final
                    // text snapshot doesn't repeat signatures/citations.
                    if let Some(old) = self
                        .state
                        .messages
                        .iter()
                        .find(|m| m.scope.same_owner(s) && m.value.id == *key)
                    {
                        match (old.value.blocks.first(), blocks.first_mut()) {
                            (
                                Some(ContentBlock::Text { citations, .. }),
                                Some(ContentBlock::Text { citations: c, .. }),
                            ) => *c = citations.clone(),
                            (
                                Some(ContentBlock::Thinking { signature, .. }),
                                Some(ContentBlock::Thinking { signature: s, .. }),
                            ) => *s = signature.clone(),
                            _ => {}
                        }
                    }
                    self.push(
                        s,
                        Change::Message(MessageView {
                            phase: None,
                            id: key.clone(),
                            role: *role,
                            blocks,
                            state: *state,
                            final_: *final_,
                        }),
                        out,
                    );
                }
            }
            AgentEvent::ToolCallUpsert {
                key,
                name,
                title,
                status,
                input,
                output,
                error,
            } => {
                let mut tool = self.tool(s, key);
                if let Some(n) = name {
                    tool.name = n.clone();
                }
                if title.is_some() {
                    tool.title = title.clone();
                }
                tool.status = *status;
                // Output deltas repeat the compatibility input. Preserve the typed
                // arguments already projected from the original tool invocation.
                if let Some(input) = input
                    && tool.input_text.as_ref() != Some(input)
                {
                    tool.input = serde_json::from_str(input).ok();
                    tool.input_text = Some(input.clone());
                }
                if let Some(output) = output {
                    tool.output = vec![ContentBlock::text(output)];
                    tool.combined_output = Some(output.clone());
                }
                tool.error = error.clone();
                self.push(s, Change::Tool(Box::new(tool)), out);
            }
            AgentEvent::PlanUpsert { plan_id, entries } => {
                let mut p = self.plan(s, plan_id);
                p.kind = Some(PlanKind::Checklist);
                p.entries = entries.clone();
                self.push(s, Change::Plan(p), out);
            }
            AgentEvent::PlanText {
                key,
                text,
                append,
                final_,
            } => {
                let mut p = self.plan(s, key);
                p.kind = Some(PlanKind::Proposal);
                if *append {
                    p.text.push_str(text);
                } else if !text.is_empty() || !*final_ {
                    p.text = text.clone();
                }
                p.final_ = *final_;
                self.push(s, Change::Plan(p), out);
            }
            // Root lifecycle is normalized by the repository, also for custom
            // adapters and transport failures outside provider parser callbacks.
            _ => {}
        }
    }
}
/// A nested stream has display output of its own, but only the owning turn can change
/// the root run's lifecycle. Keep its diagnostics with the same scope as its messages.
pub(super) fn retain_scoped_output(events: &mut Vec<AgentEvent>, scope: &Scope) {
    events.retain_mut(|e| match e {
        AgentEvent::Notice { level, text, retry } => {
            *e = AgentEvent::Normalized(Box::new(NormalizedEvent {
                scope: scope.clone(),
                change: Change::Notice {
                    retry: *retry,
                    level: *level,
                    text: std::mem::take(text),
                },
            }));
            true
        }
        AgentEvent::Protocol(_) | AgentEvent::Normalized(_) => true,
        _ => false,
    });
}

pub(crate) fn lifecycle(e: &AgentEvent) -> Option<NormalizedEvent> {
    let change = match e {
        AgentEvent::SessionReady(id) => Change::Session {
            remote_id: id.clone(),
        },
        AgentEvent::Normalized(e) => return Some(*e.clone()),
        AgentEvent::StateChanged { state, stop_reason } => Change::State {
            state: *state,
            reason: stop_reason.clone(),
        },
        AgentEvent::Finished { state, error } => Change::Settled {
            state: *state,
            error: error.clone(),
        },
        AgentEvent::Configuration {
            model, provider, ..
        } => Change::Configuration {
            model: model.clone(),
            provider: provider.clone(),
        },
        AgentEvent::Notice { level, text, retry } => Change::Notice {
            retry: *retry,
            level: *level,
            text: text.clone(),
        },
        AgentEvent::PermissionRequest {
            request_id,
            title,
            details,
        } => Change::Interaction(Interaction {
            id: request_id.clone(),
            title: title.clone(),
            followup: None,
            reply: None,
            state: InteractionState::Pending,
            body: InteractionBody::Permission {
                tool: None,
                call: None,
                files: vec![],
                input: None,
                description: details.clone(),
                choices: [("approve", "允许"), ("deny", "拒绝")]
                    .into_iter()
                    .map(|(id, label)| Choice {
                        id: id.into(),
                        label: label.into(),
                        description: None,
                    })
                    .collect(),
            },
        }),
        AgentEvent::QuestionRequest {
            request_id,
            question,
        } => Change::Interaction(Interaction {
            id: request_id.clone(),
            title: question.clone(),
            followup: None,
            reply: None,
            state: InteractionState::Pending,
            body: InteractionBody::Questions(vec![Question {
                id: "answer".into(),
                text: question.clone(),
                title: None,
                options: vec![],
                multiple: false,
                allow_text: true,
                skippable: false,
                secret: false,
            }]),
        }),
        AgentEvent::RequestOpened(r) => {
            let mut event = NormalizedEvent::root(Change::Interaction(r.interaction()));
            event.scope.item_id = r.params["tool_use_id"].as_str().map(str::to_owned);
            return Some(event);
        }
        AgentEvent::RequestResolved { request_id } => Change::InteractionResolved {
            id: request_id.clone(),
            state: InteractionState::Resolved,
        },
        _ => return None,
    };
    Some(NormalizedEvent::root(change))
}
