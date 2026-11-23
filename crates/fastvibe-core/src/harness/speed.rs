//! Output speed measures individual main-thread model requests at the live transport.
//! Persist the measurements, so replay never substitutes its own clock.
use super::{
    AgentEvent,
    model::{Change, NormalizedEvent},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, time::Instant};

pub const RECENT_READINGS: usize = 12;
const MIN_TOKENS: u64 = 50;
const MIN_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedSample {
    pub tokens: u64,
    pub elapsed_ms: u64,
    pub approximate: bool,
    pub first_token_ms: Option<u64>,
}

impl SpeedSample {
    fn measure(tokens: u64, sent: u64, first: Option<u64>, end: u64) -> Option<Self> {
        if tokens < MIN_TOKENS {
            return None;
        }
        let first = first.filter(|t| end.saturating_sub(*t) >= MIN_MS);
        let elapsed_ms = end.checked_sub(first.unwrap_or(sent))?;
        (elapsed_ms >= MIN_MS).then_some(Self {
            tokens,
            elapsed_ms,
            approximate: first.is_none(),
            first_token_ms: first.and_then(|t| t.checked_sub(sent)),
        })
    }
    pub fn rate(self) -> f64 {
        rate(self.tokens, self.elapsed_ms)
    }
}

fn rate(tokens: u64, ms: u64) -> f64 {
    if ms == 0 {
        0.
    } else {
        tokens as f64 * 1000. / ms as f64
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedTotals {
    pub tokens: u64,
    pub elapsed_ms: u64,
    pub requests: u64,
    pub approximate_requests: u64,
}

impl SpeedTotals {
    pub fn rate(self) -> f64 {
        rate(self.tokens, self.elapsed_ms)
    }
    pub fn accumulate(&mut self, other: Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.elapsed_ms = self.elapsed_ms.saturating_add(other.elapsed_ms);
        self.requests = self.requests.saturating_add(other.requests);
        self.approximate_requests = self
            .approximate_requests
            .saturating_add(other.approximate_requests);
    }
}

/// Cumulative snapshot for one turn; applying the same delivery twice is harmless.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSpeed {
    pub totals: SpeedTotals,
    pub recent: Vec<SpeedSample>,
}

impl TurnSpeed {
    fn record(&mut self, sample: SpeedSample) -> AgentEvent {
        self.totals.accumulate(SpeedTotals {
            tokens: sample.tokens,
            elapsed_ms: sample.elapsed_ms,
            requests: 1,
            approximate_requests: u64::from(sample.approximate),
        });
        if self.recent.len() == RECENT_READINGS {
            self.recent.remove(0);
        }
        self.recent.push(sample);
        AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::OutputSpeed(
            self.clone(),
        ))))
    }
}

struct ClaudeRequest {
    id: String,
    sent: u64,
    first: u64,
    initial_tokens: u64,
    output: u64,
}

pub(super) struct LiveSpeed {
    origin: Instant,
    sent: u64,
    turn: TurnSpeed,
    first_delta: Option<u64>,
    codex_total: Option<u64>,
    codex_pending: bool,
    claude_request: Option<ClaudeRequest>,
    claude_finished: HashSet<String>,
}

impl LiveSpeed {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            sent: 0,
            turn: TurnSpeed::default(),
            first_delta: None,
            codex_total: None,
            codex_pending: true,
            claude_request: None,
            claude_finished: HashSet::new(),
        }
    }
    pub fn elapsed(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64
    }
    pub fn codex(&mut self, frame: &Value, now: u64) -> Option<AgentEvent> {
        let p = &frame["params"];
        match frame["method"].as_str()? {
            "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => {
                if p["delta"].as_str().is_some_and(|d| !d.is_empty()) {
                    self.first_delta.get_or_insert(now);
                    self.codex_pending = true;
                }
            }
            "item/completed" => match p["item"]["type"].as_str()? {
                "agentMessage" | "reasoning" | "plan" => self.codex_pending = true,
                "userMessage" => self.sent = now,
                _ => {
                    self.codex_pending = true;
                    self.sent = now;
                }
            },
            "thread/tokenUsage/updated" => {
                let usage = &p["tokenUsage"];
                let last = &usage["last"];
                let tokens = last["outputTokens"].as_u64()?;
                let total = usage["total"]["totalTokens"]
                    .as_u64()
                    .or_else(|| usage["total"]["outputTokens"].as_u64());
                // Resumes and duplicate usage updates can repeat the previous request.
                if total.map_or(!self.codex_pending, |value| Some(value) == self.codex_total) {
                    return None;
                }
                self.codex_total = total;
                let first = self
                    .first_delta
                    .take()
                    .filter(|_| last["reasoningOutputTokens"].as_u64().unwrap_or(0) == 0);
                let sent = std::mem::replace(&mut self.sent, now);
                self.codex_pending = false;
                return SpeedSample::measure(tokens, sent, first, now).map(|s| self.turn.record(s));
            }
            _ => {}
        }
        None
    }
    pub fn claude(&mut self, frame: &Value, now: u64) -> Option<AgentEvent> {
        if frame["isReplay"] == true || frame["is_replay"] == true {
            return None;
        }
        match frame["type"].as_str()? {
            "user" => self.sent = now,
            "stream_event" => {
                let event = &frame["event"];
                match event["type"].as_str()? {
                    "message_start" => {
                        let msg = &event["message"];
                        let id = msg["id"].as_str()?;
                        if !self.claude_finished.contains(id)
                            && self.claude_request.as_ref().is_none_or(|r| r.id != id)
                        {
                            self.claude_request = Some(ClaudeRequest {
                                id: id.into(),
                                sent: self.sent,
                                first: now,
                                initial_tokens: msg["usage"]["output_tokens"].as_u64().unwrap_or(0),
                                output: msg["usage"]["output_tokens"].as_u64().unwrap_or(0),
                            });
                        }
                    }
                    "message_delta" => {
                        let request = self.claude_request.as_mut()?;
                        request.output = request
                            .output
                            .max(event["usage"]["output_tokens"].as_u64()?);
                    }
                    "message_stop" => {
                        let req = self.claude_request.take()?;
                        self.claude_finished.insert(req.id);
                        self.sent = now;
                        let first = (req.output > req.initial_tokens).then_some(req.first);
                        return SpeedSample::measure(req.output, req.sent, first, now)
                            .map(|s| self.turn.record(s));
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let msg = &frame["message"];
                let id = msg["id"].as_str()?;
                let output = msg["usage"]["output_tokens"].as_u64()?;
                if let Some(req) = &mut self.claude_request
                    && req.id == id
                {
                    req.output = req.output.max(output);
                } else if output > 0
                    && msg["model"] != "<synthetic>"
                    && self.claude_finished.insert(id.into())
                {
                    let sent = std::mem::replace(&mut self.sent, now);
                    return SpeedSample::measure(output, sent, None, now)
                        .map(|s| self.turn.record(s));
                }
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streamed_buffered_and_short_requests_use_distinct_timing() {
        assert!(SpeedSample::measure(49, 100, Some(500), 2000).is_none());
        assert!(SpeedSample::measure(50, 100, None, 599).is_none());
        let exact = SpeedSample::measure(50, 100, Some(200), 700).unwrap();
        assert_eq!(
            (exact.elapsed_ms, exact.first_token_ms, exact.approximate),
            (500, Some(100), false)
        );
        let buffered = SpeedSample::measure(100, 100, Some(995), 1100).unwrap();
        assert_eq!(
            (
                buffered.rate(),
                buffered.first_token_ms,
                buffered.approximate
            ),
            (100., None, true)
        );
    }

    #[test]
    fn codex_times_hidden_reasoning_from_input_and_preserves_the_next_requests_boundary() {
        let mut clock = LiveSpeed::new();
        let delta = json!({"method":"item/agentMessage/delta","params":{"delta":"a"}});
        let usage = |out, reason, total| {
            json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{
                "last":{"outputTokens":out,"reasoningOutputTokens":reason},"total":{"totalTokens":total}
            }}})
        };
        clock.codex(&delta, 1500);
        assert!(clock.codex(&usage(300, 120, 1000), 2500).is_some());
        assert!(clock.codex(&usage(300, 120, 1000), 3000).is_none());
        clock.codex(&delta, 3100);
        assert!(clock.codex(&usage(125, 0, 1500), 4100).is_some());
        let samples = &clock.turn.recent;
        assert_eq!(
            (samples[0].elapsed_ms, samples[0].approximate),
            (2500, true)
        );
        assert_eq!(
            (samples[1].elapsed_ms, samples[1].first_token_ms),
            (1000, Some(600))
        );
        assert_eq!(clock.turn.totals.tokens, 425);
    }

    #[test]
    fn claude_snapshots_only_count_once_and_replayed_or_synthetic_answers_do_not_count() {
        let mut clock = LiveSpeed::new();
        let snapshot = |id, model| json!({"type":"assistant","message":{"id":id,"model":model,"usage":{"output_tokens":100}}});
        let msg = snapshot("m", "model");
        clock.claude(&json!({"type":"user"}), 1000);
        assert!(clock.claude(&msg, 3000).is_some());
        assert!(clock.claude(&msg, 4000).is_none());
        assert!(
            clock
                .claude(&snapshot("internal", "<synthetic>"), 4500)
                .is_none()
        );
        let mut replay = snapshot("old", "model");
        replay["isReplay"] = json!(true);
        assert!(clock.claude(&replay, 5000).is_none());
        let start = json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"buffered","usage":{"output_tokens":200}}}});
        let stop = json!({"type":"stream_event","event":{"type":"message_stop"}});
        clock.claude(&start, 5500);
        assert!(clock.claude(&stop, 6000).is_some());
        let recent = &clock.turn.recent;
        assert_eq!((recent[0].tokens, recent[0].elapsed_ms), (100, 2000));
        assert_eq!((recent[1].tokens, recent[1].elapsed_ms), (200, 3000));
        assert_eq!(clock.turn.totals.approximate_requests, 2);
    }
}
