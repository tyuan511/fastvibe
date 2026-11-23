use crate::harness::protocol::claude_session;
use serde_json::Value;

/// Claude can send the explanation in an assistant envelope before a sparse failed result.
#[derive(Default)]
pub(crate) struct ClaudeDiagnostics {
    notice: Option<(Option<String>, String)>,
}

impl ClaudeDiagnostics {
    pub(crate) fn synthetic_error(frame: &Value) -> bool {
        frame["type"] == "assistant"
            && frame["message"]["model"] == "<synthetic>"
            && frame["error"].as_str().is_some_and(|s| !s.is_empty())
    }

    pub(crate) fn remember(&mut self, frame: &Value) {
        let code = frame["error"].as_str().filter(|s| !s.is_empty());
        if frame["message"]["model"] != "<synthetic>" && code.is_none() {
            return;
        }
        let text = frame["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let detail = if text.trim().is_empty() {
            code.map(str::to_owned)
        } else {
            Some(text)
        };
        self.notice = detail.map(|s| (claude_session(frame).map(str::to_owned), s));
    }

    pub(crate) fn finish(&mut self, result: &Value) -> Option<String> {
        let notice = self.notice.take().and_then(|(owner, text)| {
            owner
                .as_deref()
                .zip(claude_session(result))
                .is_none_or(|(a, b)| a == b)
                .then_some(text)
        });
        let subtype = result["subtype"].as_str().unwrap_or_default();
        if result["is_error"] != true && !subtype.starts_with("error") {
            return None;
        }
        let errors = result["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !errors.is_empty() {
            return Some(errors);
        }
        if let Some(text) = result["result"].as_str().filter(|s| !s.trim().is_empty()) {
            return Some(text.to_owned());
        }
        Some(notice.unwrap_or_else(|| {
            match subtype {
                "error_max_turns" => "已达到本次运行的轮数上限。",
                "error_max_budget_usd" => "已达到本次运行的费用上限。",
                "error_max_structured_output_retries" => "多次尝试后仍无法生成所需格式的结果。",
                _ => "本次运行未能完成，详情见活动记录。",
            }
            .into()
        }))
    }
}
