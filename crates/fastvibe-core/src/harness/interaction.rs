mod form;
use super::protocol::string;
use super::{model::*, *};
use form::validate_form;
use form::{form_fields, representable_properties, schema_has_complex_rules, supported_field};
pub use form::{form_web_target, form_web_url};

pub(crate) const PLAN_REVIEW_TOOL: &str = "planReview";

pub fn approval_plan_markdown<'a>(tool: Option<&str>, input: Option<&'a Value>) -> Option<&'a str> {
    if !matches!(tool, Some("ExitPlanMode" | PLAN_REVIEW_TOOL)) {
        return None;
    }
    input?["plan"]
        .as_str()
        .filter(|plan| !plan.trim().is_empty())
}
impl HarnessRequest {
    pub fn interaction(&self) -> Interaction {
        let p = &self.params;
        let title = string(&p["title"])
            .or_else(|| string(&p["message"]))
            .or_else(|| string(&p["reason"]))
            .unwrap_or_else(|| match self.kind {
                RequestKind::Questions => "需要回答".into(),
                RequestKind::Permission => "请求审批".into(),
                RequestKind::Elicitation => "补充信息".into(),
                _ => "外部服务请求".into(),
            });
        let body = match self.kind {
            RequestKind::Questions => {
                let qs = if self.harness == HarnessId::Codex {
                    &p["questions"]
                } else {
                    &p["input"]["questions"]
                };
                InteractionBody::Questions(
                    qs.as_array()
                        .into_iter()
                        .flatten()
                        .map(|q| Question {
                            id: if self.harness == HarnessId::Codex {
                                q["id"].as_str()
                            } else {
                                q["question"].as_str()
                            }
                            .unwrap_or("")
                            .into(),
                            title: string(&q["header"]),
                            text: q["question"].as_str().unwrap_or("").into(),
                            options: q["options"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|o| {
                                    o["label"].as_str().map(|label| Choice {
                                        id: label.into(),
                                        label: label.into(),
                                        description: string(&o["description"]),
                                    })
                                })
                                .collect(),
                            multiple: q["multiSelect"].as_bool().unwrap_or(false),
                            allow_text: self.harness == HarnessId::ClaudeCode
                                || q["isOther"].as_bool() == Some(true)
                                || q["options"].as_array().is_none_or(Vec::is_empty),
                            skippable: matches!(
                                self.harness,
                                HarnessId::Codex | HarnessId::ClaudeCode
                            ),
                            secret: q["isSecret"].as_bool().unwrap_or(false),
                        })
                        .collect(),
                )
            }
            RequestKind::Permission => {
                let mut choices = vec![choice("approve", "Allow"), choice("deny", "Deny")];
                if self.is_claude_plan_review() {
                    choices = super::approval::ApprovalMode::CLAUDE_BUILD_MODES
                        .into_iter()
                        .filter_map(|mode| {
                            Some(Choice {
                                id: mode.build_choice_id()?.into(),
                                label: mode.label().into(),
                                description: Some(mode.description().into()),
                            })
                        })
                        .chain([choice("deny", "继续计划")])
                        .collect();
                } else if self.method == "item/permissions/requestApproval" {
                    choices = vec![
                        choice("approve", "Allow for turn"),
                        choice("approve_session", "Allow for session"),
                        choice("deny", "Deny"),
                    ];
                } else if let Some(available) =
                    p["availableDecisions"].as_array().filter(|v| !v.is_empty())
                {
                    choices.clear();
                    for (id, label, wire) in [
                        ("approve", "Allow", "accept"),
                        ("approve_session", "Allow for session", "acceptForSession"),
                        ("deny", "Deny", "decline"),
                        ("cancel", "Cancel", "cancel"),
                    ] {
                        if available.iter().any(|d| d == wire) {
                            choices.push(choice(id, label));
                        }
                    }
                } else if self.method == "item/fileChange/requestApproval" {
                    choices = vec![
                        choice("approve", "Allow"),
                        choice("approve_session", "Allow for session"),
                        choice("deny", "Deny"),
                        choice("cancel", "Cancel"),
                    ];
                } else if self.method == "item/commandExecution/requestApproval"
                    && !p["additionalPermissions"].is_null()
                {
                    choices = vec![choice("approve", "Allow"), choice("cancel", "Cancel")];
                }
                InteractionBody::Permission {
                    tool: string(&p["tool_name"]).or_else(|| match self.method.as_str() {
                        "item/commandExecution/requestApproval" | "execCommandApproval" => {
                            Some("commandExecution".into())
                        }
                        "item/fileChange/requestApproval" | "applyPatchApproval" => {
                            Some("fileChange".into())
                        }
                        "item/permissions/requestApproval" => Some("permissions".into()),
                        _ => None,
                    }),
                    call: p["itemId"]
                        .as_str()
                        .zip(p["threadId"].as_str())
                        .filter(|_| self.harness == HarnessId::Codex)
                        .map(|(id, thread)| {
                            Box::new(ApprovalCall {
                                item_id: id.into(),
                                session_id: thread.into(),
                                turn_id: string(&p["turnId"]),
                            })
                        }),
                    files: if matches!(
                        p["tool_name"].as_str(),
                        Some("Edit" | "Write" | "MultiEdit")
                    ) {
                        super::projection::claude_files(&p["input"], p["tool_name"] == "Write")
                    } else {
                        vec![]
                    },
                    input: permission_input(p),
                    description: string(&p["description"])
                        .or_else(|| string(&p["reason"]))
                        .or_else(|| string(&p["input"]["description"])),
                    choices,
                }
            }
            RequestKind::Elicitation => {
                let mode = p["mode"].as_str();
                let verification =
                    self.harness == HarnessId::Codex && mode == Some("openai/userVerification");
                let message = if verification {
                    string(&p["description"])
                } else {
                    string(&p["message"])
                };
                let empty_schema = json!({});
                let schema = p
                    .get("requestedSchema")
                    .or_else(|| p.get("requested_schema"))
                    .unwrap_or(&empty_schema);
                let link = mode == Some("url") || (mode.is_none() && p["url"].is_string());
                let url = link.then(|| string(&p["url"])).flatten();
                let fields = if link || verification {
                    vec![]
                } else {
                    form_fields(schema)
                };
                let supported = if link {
                    url.as_deref().and_then(form_web_target).is_some()
                } else if verification {
                    message.as_deref().is_some_and(|s| !s.trim().is_empty())
                } else {
                    matches!(mode, None | Some("form"))
                        && schema.is_object()
                        && representable_properties(schema)
                        && schema.get("required").is_none_or(|r| {
                            r.as_array().is_some_and(|names| {
                                names.iter().all(|n| {
                                    n.as_str()
                                        .is_some_and(|k| schema["properties"].get(k).is_some())
                                })
                            })
                        })
                        && schema.get("type").is_none_or(|s| s == "object")
                        && fields.iter().all(supported_field)
                        && !schema_has_complex_rules(schema)
                };
                let server = ["mcp_server_name", "server_name", "serverName"]
                    .iter()
                    .find_map(|k| string(&p[*k]));
                let page = if link && self.harness == HarnessId::ClaudeCode {
                    string(&p["elicitation_id"])
                        .or_else(|| string(&p["elicitationId"]))
                        .zip(server.clone())
                        .map(|(id, server)| FormPage {
                            id,
                            server,
                            completed: false,
                        })
                } else {
                    None
                };
                InteractionBody::Form {
                    page,
                    message,
                    server: [
                        "displayName",
                        "display_name",
                        "serverName",
                        "server_name",
                        "mcp_server_name",
                    ]
                    .iter()
                    .find_map(|k| string(&p[*k]).filter(|s| !s.trim().is_empty())),
                    fields,
                    url,
                    supported,
                }
            }
            // Arbitrary dialog kinds define their own schemas. No guessed actions.
            _ => InteractionBody::Service {
                kind: if self.kind == RequestKind::Dialog {
                    p["dialog_kind"].as_str().unwrap_or("dialog").into()
                } else {
                    self.method.clone()
                },
            },
        };
        Interaction {
            id: self.request_id.clone(),
            title,
            body,
            followup: None,
            reply: None,
            state: InteractionState::Pending,
        }
    }
}
fn permission_input(params: &Value) -> Option<Value> {
    if let Some(input) = params.get("input").or_else(|| params.get("permissions")) {
        return Some(input.clone());
    }
    let mut args = serde_json::Map::new();
    for key in [
        "command",
        "cwd",
        "additionalPermissions",
        "networkApprovalContext",
        "grantRoot",
        "fileChanges",
    ] {
        if let Some(value) = params.get(key).filter(|value| !value.is_null()) {
            args.insert(key.into(), value.clone());
        }
    }
    (!args.is_empty()).then_some(Value::Object(args))
}

impl Interaction {
    /// Keep the proposal the user could review. Later tool results may describe different edits.
    fn capture_files(files: &[FileChange]) -> Vec<FileChange> {
        let mut files = files.to_vec();
        for file in &mut files {
            // Older Codex projections kept add/delete contents in the wire's `diff` field.
            match file.kind {
                FileChangeKind::Add if file.after.is_none() => file.after = file.diff.take(),
                FileChangeKind::Delete if file.before.is_none() => file.before = file.diff.take(),
                _ => {}
            }
        }
        files
    }

    pub(super) fn observe_approval_tool(&mut self, scope: &Scope, item: &ToolView) {
        if self.state != InteractionState::Pending || self.reply.is_some() {
            return;
        }
        let InteractionBody::Permission {
            call: Some(call),
            tool,
            files,
            input,
            ..
        } = &mut self.body
        else {
            return;
        };
        if !call.matches(scope, item) {
            return;
        }
        match tool.as_deref() {
            Some("fileChange") => *files = Self::capture_files(&item.files),
            Some("commandExecution") if item.command.is_some() || item.cwd.is_some() => {
                let args = input.get_or_insert_with(|| json!({}));
                if let Some(args) = args.as_object_mut() {
                    for (key, value) in [("command", &item.command), ("cwd", &item.cwd)] {
                        if let Some(value) = value {
                            args.entry(key).or_insert_with(|| json!(value));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
fn choice(id: &str, label: &str) -> Choice {
    Choice {
        id: id.into(),
        label: label.into(),
        description: None,
    }
}
impl Interaction {
    pub fn waits_for_user(&self) -> bool {
        self.followup.is_none() && self.state == InteractionState::Pending
    }

    pub fn plan_markdown(&self) -> Option<&str> {
        let InteractionBody::Permission {
            tool: Some(tool),
            input: Some(input),
            ..
        } = &self.body
        else {
            return None;
        };
        approval_plan_markdown(Some(tool), Some(input))
    }

    /// The driver has completed its turn. This decision can start a new turn.
    pub fn is_detached_plan_review(&self) -> bool {
        self.followup.is_some()
            && matches!(&self.body, InteractionBody::Permission { tool: Some(tool), .. }
                if tool == PLAN_REVIEW_TOOL)
    }

    pub fn plan_build_choices(
        &self,
    ) -> impl Iterator<Item = (super::approval::ApprovalMode, &Choice)> {
        use super::approval::ApprovalMode;
        let choices = match &self.body {
            InteractionBody::Permission {
                tool: Some(tool),
                choices,
                ..
            } if tool == "ExitPlanMode"
                && choices.iter().any(|choice| {
                    matches!(
                        ApprovalMode::from_build_choice(&choice.id),
                        Some(ApprovalMode::AcceptEdits | ApprovalMode::ClaudeAuto)
                    )
                }) =>
            {
                choices.as_slice()
            }
            _ => &[],
        };
        choices
            .iter()
            .filter_map(|choice| Some((ApprovalMode::from_build_choice(&choice.id)?, choice)))
    }

    pub fn can_revise_plan(&self) -> bool {
        self.plan_markdown().is_some()
            && matches!(&self.body, InteractionBody::Permission { choices, .. }
                if choices.iter().any(|choice| choice.id == "deny"))
    }

    pub fn recordable_reply(&self, response: &InteractionResponse) -> Option<InteractionReply> {
        match (&self.body, response) {
            (InteractionBody::Questions(questions), InteractionResponse::Answers(answers)) => {
                let mut records = BTreeMap::new();
                for question in questions {
                    let Some(values) = answers.get(&question.id) else {
                        if question.skippable {
                            continue;
                        }
                        return None;
                    };
                    let answer = if question.secret {
                        AnswerRecord::Private
                    } else {
                        AnswerRecord::Visible(
                            values
                                .iter()
                                .map(|value| {
                                    question
                                        .options
                                        .iter()
                                        .find(|o| &o.id == value)
                                        .map(|o| &o.label)
                                        .unwrap_or(value)
                                        .clone()
                                })
                                .collect(),
                        )
                    };
                    records.insert(question.id.clone(), answer);
                }
                Some(InteractionReply::Answers(records))
            }
            (
                InteractionBody::Permission { .. } | InteractionBody::Dialog { .. },
                InteractionResponse::Choice(id),
            ) => Some(InteractionReply::Choice(id.clone())),
            (_, InteractionResponse::RevisePlan { note })
                if self.can_revise_plan() && !note.trim().is_empty() =>
            {
                Some(InteractionReply::RevisePlan {
                    note: note.trim().to_owned(),
                })
            }
            (InteractionBody::Form { url: Some(_), .. }, InteractionResponse::Form(_)) => {
                Some(InteractionReply::Choice("open".into()))
            }
            (InteractionBody::Form { fields, .. }, InteractionResponse::Form(values)) => {
                let answers: BTreeMap<_, _> = fields
                    .iter()
                    .filter_map(|f| {
                        values
                            .get(&f.id)
                            .map(|value| (f.id.clone(), f.recorded_answer(value)))
                    })
                    .collect();
                Some(if answers.is_empty() {
                    InteractionReply::Submitted
                } else {
                    InteractionReply::Answers(answers)
                })
            }
            (InteractionBody::Form { .. }, InteractionResponse::Choice(id))
                if matches!(id.as_str(), "open" | "decline") =>
            {
                Some(InteractionReply::Choice(id.clone()))
            }
            (_, InteractionResponse::Cancel) => Some(InteractionReply::Cancel),
            _ => None,
        }
    }

    /// Validate user input before dispatch, shared by desktop and harnesses.
    pub fn validate_response(&self, response: &InteractionResponse) -> Result<()> {
        anyhow::ensure!(
            self.state == InteractionState::Pending,
            "Interaction is no longer pending"
        );
        match (&self.body, response) {
            (InteractionBody::Questions(questions), InteractionResponse::Answers(answers)) => {
                anyhow::ensure!(
                    answers
                        .keys()
                        .all(|id| questions.iter().any(|q| &q.id == id)),
                    "Unknown question"
                );
                for q in questions {
                    let Some(answer) = answers.get(&q.id) else {
                        anyhow::ensure!(q.skippable, "Missing question answer");
                        continue;
                    };
                    anyhow::ensure!(
                        !answer.is_empty() && answer.iter().all(|a| !a.trim().is_empty()),
                        "Answer cannot be empty"
                    );
                    anyhow::ensure!(
                        q.multiple || answer.len() == 1,
                        "Question requires one answer"
                    );
                    anyhow::ensure!(
                        q.allow_text || answer.iter().all(|a| q.options.iter().any(|o| &o.id == a)),
                        "Answer is not an available option"
                    );
                }
                Ok(())
            }
            (
                InteractionBody::Permission { choices, .. } | InteractionBody::Dialog { choices },
                InteractionResponse::Choice(id),
            ) => {
                anyhow::ensure!(
                    choices.iter().any(|c| &c.id == id),
                    "Decision is not available"
                );
                Ok(())
            }
            (_, InteractionResponse::RevisePlan { note }) if self.can_revise_plan() => {
                anyhow::ensure!(!note.trim().is_empty(), "Plan feedback cannot be empty");
                Ok(())
            }
            (
                InteractionBody::Form {
                    fields,
                    url,
                    supported,
                    ..
                },
                InteractionResponse::Form(data),
            ) => {
                anyhow::ensure!(*supported, "This form needs a provider-specific handler");
                if let Some(url) = url {
                    anyhow::ensure!(
                        form_web_target(url).is_some() && data.is_empty(),
                        "无法打开此链接"
                    );
                    return Ok(());
                }
                validate_form(fields, data)
            }
            (InteractionBody::Form { url, supported, .. }, InteractionResponse::Choice(id)) => {
                anyhow::ensure!(
                    id == "decline"
                        || (id == "open"
                            && *supported
                            && url.as_deref().and_then(form_web_target).is_some()),
                    "此选项不可用"
                );
                Ok(())
            }
            (
                InteractionBody::Form { .. } | InteractionBody::Permission { .. },
                InteractionResponse::Cancel,
            ) => Ok(()),
            _ => anyhow::bail!("Response does not match this interaction"),
        }
    }
}
