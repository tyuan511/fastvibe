//! Prompt cache activity is timestamped once at live ingress. Replaying a saved
//! event must never make an old cache look warm again.
use super::{
    AgentEvent,
    model::{Change, NormalizedEvent},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptCache {
    pub requested_ms: u64,
    /// Only a duration reported by the service belongs in the stored event.
    pub ttl_ms: Option<u64>,
    /// Provider estimate for the account and model used for this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_ttl_ms: Option<u64>,
}

impl PromptCache {
    pub fn expiry(self) -> Option<CacheExpiry> {
        let ttl_ms = self.ttl_ms.or(self.estimated_ttl_ms).filter(|n| *n > 0)?;
        Some(CacheExpiry {
            requested_ms: self.requested_ms,
            ttl_ms,
            estimated: self.ttl_ms.is_none(),
        })
    }

    fn event(self) -> AgentEvent {
        AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::PromptCache(self))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheExpiry {
    pub requested_ms: u64,
    pub ttl_ms: u64,
    pub estimated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachePhase {
    Warm,
    Ending,
    Expired,
}

impl CacheExpiry {
    pub fn left(self, now: u64) -> u64 {
        self.requested_ms
            .saturating_add(self.ttl_ms)
            .saturating_sub(now)
            .min(self.ttl_ms)
    }
    pub fn ending_window(self) -> u64 {
        if self.ttl_ms >= HOUR {
            5 * MINUTE
        } else {
            MINUTE
        }
    }
    pub fn phase(self, now: u64) -> CachePhase {
        match self.left(now) {
            0 => CachePhase::Expired,
            left if left <= self.ending_window() => CachePhase::Ending,
            _ => CachePhase::Warm,
        }
    }
}

/// The Kettu Codex estimate applies to the native OpenAI provider only.
fn openai_estimate(model: &str) -> u64 {
    let model = model.to_ascii_lowercase();
    let parse = |s: &str| {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        Some((s.get(..digits)?.parse::<u64>().ok()?, digits))
    };
    let version = |s: &str| {
        let s = s.strip_prefix("gpt-")?;
        let (major, n) = parse(s)?;
        let minor = s[n..]
            .strip_prefix('.')
            .and_then(parse)
            .map_or(0, |(v, _)| v);
        Some((major, minor))
    };
    let v = version(&model).or_else(|| version(model.split_once('/')?.1));
    if v.is_some_and(|v| v >= (5, 5)) {
        30 * MINUTE
    } else {
        5 * MINUTE
    }
}

fn counted(usage: &Value, fields: &[&str]) -> bool {
    fields
        .iter()
        .any(|key| usage[key].as_u64().is_some_and(|v| v > 0))
}

fn written_ttl(usage: &Value) -> Option<u64> {
    let split = &usage["cache_creation"];
    if counted(split, &["ephemeral_5m_input_tokens"]) {
        Some(5 * MINUTE)
    } else if counted(split, &["ephemeral_1h_input_tokens"]) {
        Some(HOUR)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct CodexCache {
    previous: Option<Value>,
    estimate: Option<u64>,
    latest: Option<PromptCache>,
}

impl CodexCache {
    pub fn account(&mut self, reply: &Value, model: &str) -> Option<AgentEvent> {
        if !matches!(
            reply["result"]["account"]["type"].as_str(),
            Some("chatgpt" | "apiKey")
        ) {
            return None;
        }
        self.estimate = Some(openai_estimate(model));
        let cache = self.latest.as_mut()?;
        cache.estimated_ttl_ms = self.estimate;
        Some(cache.event())
    }

    pub fn observe(&mut self, frame: &Value, live_at: Option<u64>) -> Option<AgentEvent> {
        if frame["method"] != "thread/tokenUsage/updated" {
            return None;
        }
        let usage = &frame["params"]["tokenUsage"];
        let last = &usage["last"];
        if !counted(
            last,
            &[
                "inputTokens",
                "cachedInputTokens",
                "outputTokens",
                "totalTokens",
            ],
        ) {
            return None;
        }
        // Context-window corrections are not another model request.
        let counts = usage
            .get("total")
            .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
            .unwrap_or(last);
        if self.previous.as_ref() == Some(counts) {
            return None;
        }
        self.previous = Some(counts.clone());
        let reading = PromptCache {
            requested_ms: live_at?,
            ttl_ms: None,
            estimated_ttl_ms: self.estimate,
        };
        self.latest = Some(reading);
        Some(reading.event())
    }
}

#[derive(Default)]
pub(super) struct ClaudeCache {
    seen: HashSet<String>,
    current: String,
    reading: Option<PromptCache>,
    current_has_ttl: bool,
}

impl ClaudeCache {
    /// A stream start and the final assistant snapshot can describe one request.
    /// Later snapshots may supply its duration without renewing its timestamp.
    pub fn observe(&mut self, frame: &Value, now: u64, allow_result: bool) -> Option<AgentEvent> {
        if frame["isReplay"] == true || frame["is_replay"] == true || frame["isSidechain"] == true {
            return None;
        }
        let message = match frame["type"].as_str()? {
            "stream_event" if frame["event"]["type"] == "message_start" => {
                &frame["event"]["message"]
            }
            "assistant" => &frame["message"],
            "result"
                if allow_result
                    && self.reading.is_none()
                    && frame["subtype"] == "success"
                    && frame["is_error"] != true =>
            {
                frame
            }
            _ => return None,
        };
        if message["model"] == "<synthetic>"
            || frame["isApiErrorMessage"] == true
            || frame["error"].is_string()
        {
            return None;
        }
        let usage = &message["usage"];
        // Result counters can aggregate delegated work. Only an actual root assistant
        // message can report how long its prefix was written for.
        let ttl = (frame["type"] != "result")
            .then(|| written_ttl(usage))
            .flatten();
        let id = if frame["type"] == "result" {
            // A result is counted only for adapters that omitted the assistant request entirely.
            ""
        } else {
            message["id"].as_str().filter(|id| !id.is_empty())?
        };
        if !self.seen.contains(id) {
            if ttl.is_none()
                && !counted(
                    usage,
                    &[
                        "input_tokens",
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                        "output_tokens",
                    ],
                )
            {
                return None;
            }
            self.seen.insert(id.into());
            self.current = id.into();
            self.current_has_ttl = ttl.is_some();
            let reading = PromptCache {
                requested_ms: now,
                ttl_ms: ttl.or(self.reading.and_then(|r| r.ttl_ms)),
                estimated_ttl_ms: None,
            };
            self.reading = Some(reading);
            return Some(reading.event());
        }
        if self.current == id {
            let reading = self.reading.as_mut()?;
            self.current_has_ttl |= ttl.is_some();
            if ttl.is_some() && ttl != reading.ttl_ms {
                reading.ttl_ms = ttl;
                return Some(reading.event());
            }
        }
        None
    }

    pub fn missing_ttl(&self) -> bool {
        self.reading.is_some() && !self.current_has_ttl
    }

    pub fn with_ttl(&self, ttl: u64) -> Option<AgentEvent> {
        let mut reading = self.reading?;
        reading.ttl_ms = Some(ttl);
        Some(reading.event())
    }
}

mod transcript;
pub(super) use transcript::transcript_ttl;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_versions_and_phase_boundaries() {
        for (model, minutes) in [
            ("GPT-5.5", 30),
            ("openai/gpt-5.10-sol/high", 30),
            ("gpt-6", 30),
            ("gpt-5.4", 5),
            ("gpt-5", 5),
            ("other", 5),
        ] {
            assert_eq!(openai_estimate(model), minutes * MINUTE);
        }
        for (ttl, ending) in [
            (5 * MINUTE, MINUTE),
            (30 * MINUTE, MINUTE),
            (HOUR, 5 * MINUTE),
        ] {
            let expiry = CacheExpiry {
                requested_ms: 12,
                ttl_ms: ttl,
                estimated: false,
            };
            assert_eq!(expiry.left(0), ttl);
            assert_eq!(expiry.phase(11 + ttl - ending), CachePhase::Warm);
            assert_eq!(expiry.phase(12 + ttl - ending), CachePhase::Ending);
            assert_eq!(expiry.phase(11 + ttl), CachePhase::Ending);
            assert_eq!(expiry.phase(12 + ttl), CachePhase::Expired);
        }
    }

    #[test]
    fn claude_root_snapshots_enrich_the_original_stamp() {
        let snap = |id, usage| json!({"type":"assistant","message":{"id":id,"usage":usage}});
        let five = json!({"cache_creation":{"ephemeral_5m_input_tokens":1, "ephemeral_1h_input_tokens":10}});
        let hour = json!({"cache_creation":{"ephemeral_1h_input_tokens":12}});
        let mut cache = ClaudeCache::default();
        for flag in ["isReplay", "is_replay", "isSidechain", "isApiErrorMessage"] {
            let mut frame = snap("ignored", hour.clone());
            frame[flag] = json!(true);
            assert!(cache.observe(&frame, 1, true).is_none());
        }
        let mut synth = snap("internal", hour.clone());
        synth["message"]["model"] = json!("<synthetic>");
        assert!(cache.observe(&synth, 1, true).is_none());
        let result = json!({"type":"result","subtype":"success", "usage":{"input_tokens":10}});
        assert!(cache.observe(&result, 1, false).is_none());
        assert!(
            cache
                .observe(&snap("a", json!({"input_tokens":5})), 10, true)
                .is_some()
        );
        assert!(cache.missing_ttl());
        assert!(cache.observe(&snap("a", hour.clone()), 12, true).is_some());
        assert_eq!(
            cache.reading,
            Some(PromptCache {
                requested_ms: 10,
                ttl_ms: Some(HOUR),
                estimated_ttl_ms: None
            })
        );
        assert!(cache.observe(&snap("a", hour.clone()), 13, true).is_none());
        assert!(cache.observe(&snap("b", five), 20, true).is_some());
        assert!(cache.observe(&snap("a", hour), 25, true).is_none());
        assert!(cache.observe(&result, 26, true).is_none());
        assert_eq!(
            cache.reading,
            Some(PromptCache {
                requested_ms: 20,
                ttl_ms: Some(5 * MINUTE),
                estimated_ttl_ms: None
            })
        );
    }

    #[test]
    fn only_confirmed_openai_accounts_can_supply_an_estimate() {
        let usage = json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{
            "last":{"inputTokens":100},"total":{"totalTokens":140}
        }}});
        for (account, ttl) in [
            (json!(null), None),
            (json!({"type":"gcp"}), None),
            (json!({"type":"amazonBedrock"}), None),
            (json!({"type":"apiKey"}), Some(30 * MINUTE)),
            (json!({"type":"chatgpt"}), Some(30 * MINUTE)),
        ] {
            let mut cache = CodexCache::default();
            cache.observe(&usage, Some(500)).unwrap();
            cache.account(&json!({"result":{"account":account}}), "GPT-6.2-Sol");
            let latest = cache.latest.unwrap();
            assert_eq!(latest.requested_ms, 500);
            assert_eq!(latest.estimated_ttl_ms, ttl);
            assert!(latest.ttl_ms.is_none());
        }
        let mut restored = CodexCache::default();
        assert!(restored.observe(&usage, None).is_none());
        assert!(restored.observe(&usage, Some(500)).is_none());
        assert!(restored.latest.is_none());
    }

    #[test]
    fn codex_duplicate_counts_and_window_corrections_do_not_renew() {
        let mut cache = CodexCache::default();
        let mut frame = json!({"method":"thread/tokenUsage/updated", "params":{"tokenUsage":{
            "last":{"inputTokens":0,"outputTokens":0},"total":{"totalTokens":500}
        }}});
        assert!(cache.observe(&frame, Some(1)).is_none());
        frame["params"]["tokenUsage"]["last"]["inputTokens"] = json!(100);
        assert!(cache.observe(&frame, Some(2)).is_some());
        frame["params"]["tokenUsage"]["modelContextWindow"] = json!(96000);
        assert!(cache.observe(&frame, Some(3)).is_none());
        frame["params"]["tokenUsage"]["total"]["totalTokens"] = json!(600);
        assert!(cache.observe(&frame, Some(4)).is_some());
    }
}
