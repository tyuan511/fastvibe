use super::protocol::{ProtocolEvent, string};
use super::*;
use crate::session::Role;
use std::collections::{HashMap, HashSet};

/// Own one parser per run so output deltas become cumulative tool snapshots.
#[derive(Default)]
pub struct CodexParser {
    projector: super::projection::Projector,
    tools: HashMap<String, ToolSnapshot>,
    completed_items: HashSet<(Option<String>, String)>,
}
#[derive(Default)]
pub(super) struct ToolSnapshot {
    pub name: Option<String>,
    pub input: Option<String>,
    pub output: Option<String>,
    pub error: Option<String>,
}
impl ToolSnapshot {
    pub fn event(&self, key: String, status: ToolStatus) -> AgentEvent {
        AgentEvent::ToolCallUpsert {
            key,
            name: self.name.clone(),
            title: None,
            status,
            input: self.input.clone(),
            output: self.output.clone(),
            error: self.error.clone(),
        }
    }
}
pub(super) fn display(v: &Value) -> Option<String> {
    if v.is_null() {
        None
    } else {
        Some(
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string()),
        )
    }
}

/// Nonblocking questions arrive as assistant messages. Their titles and choices
/// can be present even when the text snapshot is empty or only repeats a title.
pub(super) fn agent_text(item: &Value) -> std::borrow::Cow<'_, str> {
    let text = item["text"].as_str().unwrap_or_default();
    let Some(questions) = async_questions(item) else {
        return text.into();
    };
    let body = question_list(&questions);
    let introduction = question_intro(text, &questions[0].text, &body);
    match introduction {
        Some(intro) => format!("{intro}\n\n{body}").into(),
        None => body.into(),
    }
}

fn question_intro<'a>(text: &'a str, first: &str, list: &str) -> Option<&'a str> {
    let text = text.trim();
    let intro = text.strip_suffix(list).unwrap_or(text).trim_end();
    (!intro.is_empty() && intro != first).then_some(intro)
}

fn question_list(questions: &[model::Question]) -> String {
    let mut lines = vec![];
    for (i, q) in questions.iter().enumerate() {
        let (title, bullet) = if questions.len() == 1 {
            (q.text.clone(), "- ")
        } else {
            (format!("{}. {}", i + 1, q.text), "   - ")
        };
        lines.push(title);
        lines.extend(q.options.iter().map(|o| format!("{bullet}{}", o.label)));
    }
    lines.join("\n")
}

fn async_questions(item: &Value) -> Option<Vec<model::Question>> {
    use model::{Choice, Question};
    if item["type"] != "agentMessage" || item["delivery"] != "async" {
        return None;
    }
    let questions: Vec<_> = item["questions"]
        .as_array()?
        .iter()
        .enumerate()
        .filter_map(|(i, q)| {
            let title = q["title"].as_str()?.trim();
            if title.is_empty() {
                return None;
            }
            let options = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|label| Choice {
                    id: label.into(),
                    label: label.into(),
                    description: None,
                })
                .collect();
            Some(Question {
                id: i.to_string(),
                title: None,
                text: title.into(),
                options,
                multiple: false,
                allow_text: true,
                skippable: true,
                secret: false,
            })
        })
        .collect();
    (!questions.is_empty()).then_some(questions)
}

pub(crate) fn followup_question(item: &Value, scope: &model::Scope) -> Option<model::Interaction> {
    use model::{FollowupTarget, Interaction, InteractionBody, InteractionState};
    let thread = scope.session_id.as_ref()?;
    let questions = async_questions(item)?;
    let item_id = item["id"].as_str()?.to_owned();
    let title = questions.first()?.text.clone();
    Some(Interaction {
        id: followup_id(thread, &item_id),
        followup: Some(FollowupTarget {
            introduction: question_intro(
                item["text"].as_str().unwrap_or_default(),
                &title,
                &question_list(&questions),
            )
            .map(str::to_owned),
            binding: crate::session::SessionBinding {
                harness: HarnessId::Codex,
                remote_id: thread.clone(),
            },
            item_id,
        }),
        state: InteractionState::Pending,
        reply: None,
        title,
        body: InteractionBody::Questions(questions),
    })
}

fn followup_id(thread: &str, item: &str) -> String {
    format!("async:{}", json!([thread, item]))
}

pub(super) fn plan_review(plan: model::Scoped<model::PlanView>) -> Option<AgentEvent> {
    use model::{
        Change, Choice, FollowupTarget, Interaction, InteractionBody, InteractionState,
        NormalizedEvent,
    };
    let thread = plan.scope.session_id.as_ref()?;
    let turn = plan.scope.turn_id.as_ref()?;
    let item_id = plan.value.id;
    let request = Interaction {
        id: format!("local-plan:{}", json!([thread, turn, item_id])),
        title: "审批计划".into(),
        state: InteractionState::Pending,
        reply: None,
        followup: Some(FollowupTarget {
            introduction: None,
            binding: crate::session::SessionBinding {
                harness: HarnessId::Codex,
                remote_id: thread.clone(),
            },
            item_id,
        }),
        body: InteractionBody::Permission {
            tool: Some(super::interaction::PLAN_REVIEW_TOOL.into()),
            call: None,
            files: vec![],
            input: Some(json!({"plan": plan.value.text})),
            description: Some("实施后退出规划模式，沿用当前权限设置。".into()),
            choices: [("approve", "实施"), ("deny", "继续计划")]
                .into_iter()
                .map(|(id, label)| Choice {
                    id: id.into(),
                    label: label.into(),
                    description: None,
                })
                .collect(),
        },
    };
    Some(AgentEvent::Normalized(Box::new(NormalizedEvent {
        scope: plan.scope,
        change: Change::Interaction(request),
    })))
}

/// Codex replays a submitted answer as a tagged user message. Only a valid
/// question reference can settle an existing card on the owning thread.
pub(crate) fn echoed_question_answers(
    thread: &str,
    item: &Value,
) -> Option<BTreeMap<String, BTreeMap<String, Vec<String>>>> {
    if item["type"] != "userMessage" {
        return None;
    }
    let content = item["content"].as_array()?;
    let mut text = String::new();
    for block in content {
        if block["type"] != "text" {
            return None;
        }
        text.push_str(block["text"].as_str()?);
    }
    let json = text
        .trim()
        .strip_prefix("<send_user_message_question_reply>")?
        .strip_suffix("</send_user_message_question_reply>")?;
    let entries: Vec<Value> = serde_json::from_str(json).ok()?;
    let mut groups = BTreeMap::<String, BTreeMap<String, Vec<String>>>::new();
    for entry in entries {
        let (tool, item_id, index): (String, String, usize) =
            serde_json::from_str(entry["questionItemId"].as_str()?).ok()?;
        if tool != "request_user_input_async" {
            return None;
        }
        let answer = entry["answer"].as_str()?.to_owned();
        if groups
            .entry(followup_id(thread, &item_id))
            .or_default()
            .insert(index.to_string(), vec![answer])
            .is_some()
        {
            return None;
        }
    }
    Some(groups)
}

pub(crate) fn question_reply_text(
    target: &model::FollowupTarget,
    questions: &[model::Question],
    answers: &BTreeMap<String, Vec<String>>,
) -> Result<String> {
    let mut entries = Vec::new();
    for question in questions {
        if let Some(words) = answers.get(&question.id) {
            let index: usize = question.id.parse()?;
            entries.push(json!({
                "questionItemId": json!(["request_user_input_async",target.item_id,index]).to_string(),
                "question": question.text, "answer": words.join(", ")
            }));
        }
    }
    Ok(format!(
        "<send_user_message_question_reply>\n{}\n</send_user_message_question_reply>",
        serde_json::to_string(&entries)?
    ))
}

/// Keep the human-facing fields in reading order. Some event versions repeat their title
/// in the message field, and also carry routing metadata that belongs in the event journal.
pub(super) fn notice_fields(value: &Value, keys: &[&str]) -> Option<String> {
    let mut parts = Vec::new();
    for key in keys {
        if let Some(text) = value[key].as_str()
            && !text.trim().is_empty()
            && !parts.contains(&text)
        {
            parts.push(text);
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

pub(super) fn problem_text(error: &Value) -> Option<String> {
    string(error)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| notice_fields(error, &["message", "additionalDetails"]))
}

pub(super) fn retry_notice(reason: Option<String>, attempts: RetryAttempts) -> AgentEvent {
    AgentEvent::Notice {
        level: NoticeLevel::Warning,
        text: reason.unwrap_or_default(),
        retry: Some(attempts),
    }
}
pub(super) fn message(
    key: String,
    role: Role,
    kind: ContentKind,
    text: String,
    append: bool,
    done: bool,
) -> AgentEvent {
    AgentEvent::MessageUpsert {
        key,
        role,
        kind,
        text,
        append,
        final_: done,
        state: if done {
            RunState::Completed
        } else {
            RunState::Running
        },
    }
}
pub(super) fn notice(text: String, level: NoticeLevel) -> AgentEvent {
    AgentEvent::Notice {
        level,
        text,
        retry: None,
    }
}
pub(super) fn state(state: RunState) -> AgentEvent {
    AgentEvent::StateChanged {
        state,
        stop_reason: None,
    }
}
pub(super) fn usage(v: &Value, cost: Option<f64>) -> AgentEvent {
    AgentEvent::Usage {
        input_tokens: v["inputTokens"].as_u64().or(v["input_tokens"].as_u64()),
        output_tokens: v["outputTokens"].as_u64().or(v["output_tokens"].as_u64()),
        reasoning_tokens: v["reasoningOutputTokens"].as_u64(),
        cost,
    }
}
impl CodexParser {
    pub fn parse(&mut self, v: &Value) -> Vec<AgentEvent> {
        let mut events = self.parse_legacy(v);
        let wire = ProtocolEvent::codex(v);
        events.extend(self.projector.project_codex(&wire, &events));
        if let Some(end) = super::ending::TurnEndReason::event(&wire, None, &events) {
            events.push(end);
        }
        if wire.name == "item/completed"
            && let Some(id) = &wire.scope.item_id
        {
            self.completed_items
                .insert((wire.scope.session_id.clone(), id.clone()));
        } else if wire.name == "turn/completed"
            && let Some(items) = v["params"]["turn"]["items"].as_array()
        {
            // A turn snapshot can be the first delivery of completed items.
            // Feed its missing items through the same decoder, preserving their
            // order. The sole raw record is the turn the transport actually sent.
            let mut missing = Vec::new();
            for item in items {
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                let first = self
                    .completed_items
                    .insert((wire.scope.session_id.clone(), id.into()));
                if !first && item["type"] != "agentMessage" {
                    continue;
                }
                let frame = json!({"method":"item/completed","params":{
                    "threadId":wire.scope.session_id,"turnId":wire.scope.turn_id,"item":item
                }});
                let item_wire = ProtocolEvent::codex(&frame);
                if !first {
                    // A turn snapshot may complete the text or phase of an item that
                    // was already closed. Upsert it without replaying tool side effects.
                    self.projector.codex_message(&item_wire, true, &mut missing);
                    continue;
                }
                let mut decoded = self.parse_legacy(&frame);
                decoded.extend(self.projector.project_codex(&item_wire, &decoded));
                missing.extend(decoded.into_iter().skip(1));
            }
            events.splice(1..1, missing);
        }
        events
    }
    fn parse_legacy(&mut self, v: &Value) -> Vec<AgentEvent> {
        let mut out = vec![AgentEvent::Protocol(ProtocolEvent::codex(v))];
        if v.get("id").is_some() {
            return out;
        }
        let p = &v["params"];
        let owner = p["threadId"].as_str().unwrap_or("");
        let method = v["method"].as_str().unwrap_or("");
        let key = p["itemId"].as_str().unwrap_or("");
        match method {
            "thread/started" => {
                if let Some(id) = string(&p["thread"]["id"]) {
                    out.push(AgentEvent::SessionReady(id));
                }
            }
            "turn/started" => out.push(state(RunState::Running)),
            "turn/completed" => {
                let t = &p["turn"];
                let state = match t["status"].as_str() {
                    Some("completed") => RunState::Completed,
                    Some("interrupted") => RunState::Stopped,
                    _ => RunState::Failed,
                };
                out.push(AgentEvent::TurnCompleted {
                    state,
                    error: problem_text(&t["error"]),
                });
            }
            "thread/tokenUsage/updated" => out.push(usage(&p["tokenUsage"]["total"], None)),
            "turn/plan/updated" => out.push(AgentEvent::PlanUpsert {
                plan_id: p["turnId"].as_str().unwrap_or("plan").into(),
                entries: p["plan"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| PlanEntry {
                        content: e["step"].as_str().unwrap_or("").into(),
                        priority: None,
                        status: e["status"].as_str().unwrap_or("pending").into(),
                    })
                    .collect(),
            }),
            "item/plan/delta" if !key.is_empty() => out.push(AgentEvent::PlanText {
                key: key.into(),
                text: p["delta"].as_str().unwrap_or("").into(),
                append: true,
                final_: false,
            }),
            "item/agentMessage/delta" if !key.is_empty() => out.push(AgentEvent::text(
                key,
                ContentKind::Text,
                p["delta"].as_str().unwrap_or(""),
                true,
            )),
            "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryPartAdded"
                if !key.is_empty() =>
            {
                let summary = method != "item/reasoning/textDelta";
                let ix = p[if summary {
                    "summaryIndex"
                } else {
                    "contentIndex"
                }]
                .as_u64()
                .unwrap_or(0);
                out.push(message(
                    format!(
                        "{key}-{}-{ix}",
                        if summary { "summary" } else { "reasoning" }
                    ),
                    Role::Assistant,
                    ContentKind::Thinking,
                    p["delta"].as_str().unwrap_or("").into(),
                    method != "item/reasoning/summaryPartAdded",
                    false,
                ));
            }
            "item/commandExecution/outputDelta" | "item/fileChange/outputDelta"
                if !key.is_empty() =>
            {
                let tool = self.tools.entry(format!("{owner}/{key}")).or_default();
                tool.output
                    .get_or_insert_default()
                    .push_str(p["delta"].as_str().unwrap_or(""));
                out.push(tool.event(key.into(), ToolStatus::Running));
            }
            "item/started" | "item/completed" => {
                self.item(owner, &p["item"], method == "item/completed", &mut out)
            }
            "thread/compacted" => out.push(AgentEvent::Compaction {
                summary: string(&p["summary"]),
            }),
            "error" if p["willRetry"] == true => out.push(retry_notice(
                problem_text(&p["error"]),
                RetryAttempts::default(),
            )),
            "error" => out.push(notice(
                problem_text(&p["error"]).unwrap_or_else(|| "运行发生错误，详情见活动记录".into()),
                NoticeLevel::Error,
            )),
            "warning" | "guardianWarning" | "configWarning" | "deprecationNotice" => {
                out.push(notice(
                    notice_fields(p, &["summary", "message", "details", "path"])
                        .unwrap_or_else(|| "收到运行警告，详情见活动记录".into()),
                    NoticeLevel::Warning,
                ))
            }
            "model/rerouted" => {
                if let Some(model) = string(&p["toModel"]) {
                    out.push(notice(format!("模型已切换至 {model}"), NoticeLevel::Info));
                    out.push(AgentEvent::Configuration {
                        model: Some(model),
                        provider: None,
                        config: BTreeMap::new(),
                    });
                }
            }
            _ => {}
        }
        out
    }
    fn item(&mut self, owner: &str, i: &Value, done: bool, out: &mut Vec<AgentEvent>) {
        let Some(key) = string(&i["id"]).filter(|k| !k.is_empty()) else {
            return;
        };
        let typ = i["type"].as_str().unwrap_or("");
        match typ {
            "agentMessage" => out.push(message(
                key,
                Role::Assistant,
                ContentKind::Text,
                agent_text(i).into_owned(),
                false,
                done,
            )),
            // User input is already inserted by Repository::prepare. Preserve its
            // multimodal wire representation without adding a second prompt row.
            "userMessage" => {}
            "reasoning" => {
                for (field, suffix) in [("summary", "summary"), ("content", "reasoning")] {
                    for (ix, text) in i[field].as_array().into_iter().flatten().enumerate() {
                        out.push(message(
                            format!("{key}-{suffix}-{ix}"),
                            Role::Assistant,
                            ContentKind::Thinking,
                            text.as_str().unwrap_or("").into(),
                            false,
                            done,
                        ));
                    }
                }
            }
            "plan" => out.push(AgentEvent::PlanText {
                key,
                text: i["text"].as_str().unwrap_or("").into(),
                append: false,
                final_: done,
            }),
            "contextCompaction" if done => out.push(AgentEvent::Compaction { summary: None }),
            "enteredReviewMode" | "exitedReviewMode" => out.push(notice(
                i["review"].as_str().unwrap_or("").into(),
                NoticeLevel::Info,
            )),
            "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "dynamicToolCall"
            | "webSearch"
            | "imageView"
            | "imageGeneration"
            | "collabAgentToolCall"
            | "functionCallOutput"
            | "sleep" => {
                let tool = self.tools.entry(format!("{owner}/{key}")).or_default();
                tool.name = Some(if typ == "commandExecution" {
                    "Terminal".into()
                } else {
                    string(&i["tool"])
                        .or_else(|| string(&i["name"]))
                        .unwrap_or(typ.into())
                });
                let (input, output) = match typ {
                    "commandExecution" => (display(&i["command"]), display(&i["aggregatedOutput"])),
                    "mcpToolCall" => (display(&i["arguments"]), display(&i["result"])),
                    "dynamicToolCall" => (display(&i["arguments"]), display(&i["contentItems"])),
                    "functionCallOutput" => (None, display(&i["output"])),
                    "fileChange" => (display(&i["changes"]), None),
                    _ => (Some(i.to_string()), None),
                };
                if input.is_some() {
                    tool.input = input;
                }
                if output.is_some() {
                    tool.output = output;
                }
                tool.error = if typ == "mcpToolCall" {
                    problem_text(&i["error"])
                } else {
                    display(&i["error"])
                };
                let failed = matches!(i["status"].as_str(), Some("failed" | "declined"))
                    || i["success"] == false
                    || (typ == "mcpToolCall" && i["result"]["isError"] == true)
                    || !i["error"].is_null();
                out.push(tool.event(
                    key,
                    if failed {
                        ToolStatus::Failed
                    } else if done {
                        ToolStatus::Completed
                    } else {
                        ToolStatus::Running
                    },
                ));
            }
            // hookPrompt/subAgentActivity and future items are retained as typed
            // Protocol events with their complete payload, not fabricated text.
            _ => {}
        }
    }
}
/// Stateless convenience for isolated frames. Use CodexParser for a live stream.
pub fn parse_codex(v: &Value) -> Vec<AgentEvent> {
    CodexParser::default().parse(v)
}
