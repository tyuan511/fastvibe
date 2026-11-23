use super::*;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct CodexThoughts {
    threads: HashMap<String, HashMap<String, Parts>>,
}

#[derive(Default)]
struct Parts {
    summarized: bool,
    announced: bool,
    last_wire_index: Option<u64>,
    streamed: usize,
    snapshot: usize,
    incomplete_snapshot: bool,
}

impl Projector {
    /// A new part, or an item completion without final text, ends the previous streaming row.
    pub(super) fn close_thoughts(
        &mut self,
        scope: &Scope,
        except: Option<&str>,
        out: &mut Vec<AgentEvent>,
    ) {
        for saved in &mut self.state.messages {
            let m = &mut saved.value;
            if m.state.is_active()
                && Some(m.id.as_str()) != except
                && saved.scope.item_id == scope.item_id
                && saved.scope.same_owner(scope)
                && matches!(m.blocks.as_slice(), [ContentBlock::Thinking { .. }])
            {
                m.state = RunState::Completed;
                m.final_ = true;
                out.push(AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope: saved.scope.clone(),
                    change: Change::Message(m.clone()),
                })));
            }
        }
    }
}

impl CodexThoughts {
    pub(crate) fn begin_snapshot(&mut self, scope: &Scope, count: usize) {
        if let Some(item) = &scope.item_id
            && let Some(parts) = self
                .threads
                .get_mut(scope.session_id.as_deref().unwrap_or_default())
                .and_then(|items| items.get_mut(item))
        {
            parts.snapshot = 0;
            parts.incomplete_snapshot = count < parts.streamed;
            if parts.streamed == 0 {
                parts.summarized = count > 0;
            }
        }
    }

    /// Older projections recorded the wire index as the message key. An announcement starts
    /// a new visible part even when Codex reuses that index. Final arrays use positional order.
    /// Used at the adapter boundary and on saved changes so both feed the same message reducer.
    pub(crate) fn normalize(&mut self, event: &mut NormalizedEvent) -> bool {
        let Some(item) = event.scope.item_id.as_deref() else {
            return true;
        };
        let (id, text, delta, done) = match &mut event.change {
            Change::TextDelta {
                id,
                role: Role::Assistant,
                kind: ContentKind::Thinking,
                text,
            } => (id, text.as_str(), true, false),
            Change::Message(m) if m.role == Role::Assistant => {
                let [ContentBlock::Thinking { text, .. }] = m.blocks.as_slice() else {
                    return true;
                };
                (&mut m.id, text.as_str(), false, m.final_)
            }
            _ => return true,
        };
        let Some((kind, index)) = id.strip_prefix(item).and_then(|s| s.rsplit_once('-')) else {
            return true;
        };
        if !matches!(kind, "-summary" | "-reasoning") {
            return true;
        }
        let Ok(index) = index.parse::<u64>() else {
            return true;
        };
        let thread = event.scope.session_id.as_deref().unwrap_or_default();
        let parts = self
            .threads
            .entry(thread.to_owned())
            .or_default()
            .entry(item.to_owned())
            .or_default();
        if kind == "-reasoning" {
            return !parts.summarized && !text.is_empty();
        }
        if !done && !delta && text.is_empty() {
            parts.announced = true;
            parts.summarized = true;
            return false;
        }
        if done && parts.incomplete_snapshot {
            return false;
        }
        if text.is_empty() {
            return false;
        }
        parts.summarized = true;
        let ordinal = if done {
            let next = parts.snapshot;
            parts.snapshot += 1;
            next
        } else {
            if parts.announced || parts.last_wire_index != Some(index) {
                parts.streamed += 1;
            }
            parts.announced = false;
            parts.last_wire_index = Some(index);
            parts.streamed - 1
        };
        *id = format!("{item}-summary-{ordinal}");
        true
    }
}
