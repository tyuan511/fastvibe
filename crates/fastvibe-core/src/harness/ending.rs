//! A final response can be cut short even when the underlying process exits successfully.
use super::{
    AgentEvent, HarnessId, RunState,
    model::{Change, NormalizedEvent},
    protocol::ProtocolEvent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Cancelled,
    OutputLimit,
    RequestLimit,
    BudgetLimit,
    ContextLimit,
    Refusal,
    OutOfCredit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedEnd {
    pub reason: TurnEndReason,
    pub state: RunState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TurnEndReason {
    pub fn credit_error(text: &str) -> bool {
        let folded = text.to_ascii_lowercase();
        [
            "insufficient balance",
            "credit balance is too low",
            "insufficient_quota",
            "exceeded your current quota",
            "http 402 payment required",
        ]
        .iter()
        .any(|phrase| folded.contains(phrase))
    }

    fn payment_error(error: &Value) -> bool {
        if let Some(text) = error.as_str() {
            return Self::credit_error(text);
        }
        if let Some(list) = error.as_array() {
            return list.iter().any(Self::payment_error);
        }
        let Some(obj) = error.as_object() else {
            return false;
        };
        ["status", "statusCode", "httpStatusCode"]
            .iter()
            .filter_map(|key| obj.get(*key))
            .any(|v| v.as_u64() == Some(402) || v.as_str() == Some("402"))
            || [
                "code",
                "message",
                "additionalDetails",
                "data",
                "error",
                "codexErrorInfo",
                "httpConnectionFailed",
                "responseStreamDisconnected",
                "responseTooManyFailedAttempts",
            ]
            .iter()
            .filter_map(|key| obj.get(*key))
            .any(Self::payment_error)
    }

    pub(crate) fn claude(result: &Value, last_stop: Option<&str>) -> Option<Self> {
        if matches!(
            result["terminal_reason"].as_str(),
            Some("aborted_streaming" | "aborted_tools")
        ) {
            return Some(Self::Cancelled);
        }
        let failed = result["is_error"] == true
            || result["subtype"]
                .as_str()
                .is_some_and(|s| s.starts_with("error"));
        if failed
            && ["errors", "error", "result"]
                .iter()
                .any(|key| Self::payment_error(&result[*key]))
        {
            return Some(Self::OutOfCredit);
        }
        match result["subtype"].as_str() {
            Some("error_max_turns") => return Some(Self::RequestLimit),
            Some("error_max_budget_usd") => return Some(Self::BudgetLimit),
            _ => {}
        }
        let stop = if failed {
            result["stop_reason"].as_str()
        } else {
            result["stop_reason"].as_str().or(last_stop)
        };
        match stop {
            Some("max_tokens") => Some(Self::OutputLimit),
            Some("model_context_window_exceeded") => Some(Self::ContextLimit),
            Some("refusal") => Some(Self::Refusal),
            _ => None,
        }
    }

    pub(crate) fn codex(turn: &Value) -> Option<Self> {
        match turn["status"].as_str()? {
            "interrupted" => Some(Self::Cancelled),
            "failed" if Self::payment_error(&turn["error"]) => Some(Self::OutOfCredit),
            "failed" if turn["error"]["codexErrorInfo"] == "contextWindowExceeded" => {
                Some(Self::ContextLimit)
            }
            _ => None,
        }
    }

    pub(crate) fn event(
        wire: &ProtocolEvent,
        last_stop: Option<&str>,
        events: &[AgentEvent],
    ) -> Option<AgentEvent> {
        let reason = match (wire.harness, wire.name.as_str()) {
            (HarnessId::ClaudeCode, "result") => Self::claude(&wire.payload, last_stop),
            (HarnessId::Codex, "turn/completed") => Self::codex(&wire.payload["params"]["turn"]),
            _ => return None,
        };
        let (state, error) = events.iter().find_map(|e| match e {
            AgentEvent::TurnCompleted { state, error } => Some((*state, error)),
            _ => None,
        })?;
        let reason = reason.or_else(|| {
            (state == RunState::Failed && error.as_deref().is_some_and(Self::credit_error))
                .then_some(Self::OutOfCredit)
        });
        Some(AgentEvent::Normalized(Box::new(NormalizedEvent {
            scope: wire.scope.clone(),
            change: Change::TurnEnd(reason.map(|reason| ReportedEnd {
                reason,
                state,
                error: error.clone(),
            })),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::TurnEndReason;
    use super::TurnEndReason::*;
    use serde_json::json;

    #[test]
    fn settlement_and_new_results_can_supersede_an_earlier_reason() {
        use super::{ReportedEnd, RunState};
        use crate::harness::model::{Change, NormalizedEvent, ViewState};

        let mut state = ViewState::default();
        let reported = NormalizedEvent::root(Change::TurnEnd(Some(ReportedEnd {
            reason: OutOfCredit,
            state: RunState::Failed,
            error: Some("Payment declined".into()),
        })));
        state.apply(&reported);
        state.apply(&NormalizedEvent::root(Change::Settled {
            state: RunState::Failed,
            error: Some("Payment declined".into()),
        }));
        assert_eq!(state.end_reason(), Some(OutOfCredit));

        state.apply(&NormalizedEvent::root(Change::Settled {
            state: RunState::Failed,
            error: Some("Connection closed".into()),
        }));
        assert_eq!(state.end_reason(), None);

        state.apply(&reported);
        let mut child_end = NormalizedEvent::root(Change::TurnEnd(None));
        child_end.scope.parent_tool_use_id = Some("background".into());
        state.apply(&child_end);
        assert_eq!(state.end_reason(), Some(OutOfCredit));
        state.apply(&NormalizedEvent::root(Change::TurnEnd(None)));
        assert_eq!(state.end_reason(), None);
    }

    #[test]
    fn provider_results_require_evidence_for_each_kind_of_ending() {
        for (result, expected) in [
            (
                json!({"subtype":"success","result":"insufficient_quota is a code"}),
                None,
            ),
            (
                json!({"is_error":true,"result":"too many requests; retry later"}),
                None,
            ),
            (
                json!({"is_error":true,"errors":["Your credit balance is too low"]}),
                Some(OutOfCredit),
            ),
            (
                json!({"is_error":true,"error":{"data":{"statusCode":402}}}),
                Some(OutOfCredit),
            ),
            (json!({"subtype":"error_max_turns"}), Some(RequestLimit)),
            (json!({"subtype":"error_max_budget_usd"}), Some(BudgetLimit)),
            (json!({"stop_reason":"refusal"}), Some(Refusal)),
            (
                json!({"terminal_reason":"aborted_tools","stop_reason":"refusal"}),
                Some(Cancelled),
            ),
        ] {
            assert_eq!(TurnEndReason::claude(&result, None), expected);
        }
        for (error, expected) in [
            (
                json!({"codexErrorInfo":"usageLimitExceeded","message":"Quota exceeded"}),
                None,
            ),
            (
                json!({"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":402}}}),
                Some(OutOfCredit),
            ),
            (
                json!({"message":"Exceeded your current quota"}),
                Some(OutOfCredit),
            ),
            (
                json!({"codexErrorInfo":"contextWindowExceeded"}),
                Some(ContextLimit),
            ),
        ] {
            assert_eq!(
                TurnEndReason::codex(&json!({"status":"failed","error":error})),
                expected
            );
        }
    }
}
