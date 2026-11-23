use super::*;
use super::{approval::ApprovalMode, protocol::string};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestKind {
    Permission,
    Questions,
    Elicitation,
    Tool,
    Hook,
    Dialog,
    Authentication,
    Host,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HarnessRequest {
    pub harness: HarnessId,
    /// Opaque correlation key. Numeric and string JSON-RPC IDs stay distinct.
    pub request_id: String,
    pub method: String,
    pub kind: RequestKind,
    pub params: Value,
    pub wire_id: Value,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestReply {
    Success(Value),
    Error { code: i64, message: String },
}
#[derive(Default)]
pub(super) struct PendingRequests {
    pending: HashMap<String, HarnessRequest>,
}
impl PendingRequests {
    pub fn observe(&mut self, harness: HarnessId, v: &Value) -> Vec<AgentEvent> {
        let request = match harness {
            HarnessId::Codex if v.get("method").is_some() && v.get("id").is_some() => {
                let method = v["method"].as_str().unwrap_or("").to_owned();
                let kind = match method.as_str() {
                    "item/commandExecution/requestApproval"
                    | "item/fileChange/requestApproval"
                    | "item/permissions/requestApproval"
                    | "execCommandApproval"
                    | "applyPatchApproval" => RequestKind::Permission,
                    "item/tool/requestUserInput" => RequestKind::Questions,
                    "mcpServer/elicitation/request" => RequestKind::Elicitation,
                    "item/tool/call" => RequestKind::Tool,
                    "account/chatgptAuthTokens/refresh" => RequestKind::Authentication,
                    "attestation/generate" | "currentTime/read" => RequestKind::Host,
                    _ => RequestKind::Unknown,
                };
                Some(HarnessRequest {
                    harness,
                    request_id: v["id"].to_string(),
                    wire_id: v["id"].clone(),
                    method,
                    kind,
                    params: v["params"].clone(),
                })
            }
            HarnessId::ClaudeCode if v["type"] == "control_request" => string(&v["request_id"])
                .map(|request_id| {
                    let p = &v["request"];
                    let method = p["subtype"].as_str().unwrap_or("").to_owned();
                    let kind = match method.as_str() {
                        "can_use_tool" if p["tool_name"] == "AskUserQuestion" => {
                            RequestKind::Questions
                        }
                        "can_use_tool" => RequestKind::Permission,
                        "elicitation" => RequestKind::Elicitation,
                        "hook_callback" => RequestKind::Hook,
                        "request_user_dialog" => RequestKind::Dialog,
                        "mcp_message" => RequestKind::Tool,
                        _ => RequestKind::Unknown,
                    };
                    HarnessRequest {
                        harness,
                        request_id,
                        wire_id: v["request_id"].clone(),
                        method,
                        kind,
                        params: p.clone(),
                    }
                }),
            _ => None,
        };
        if let Some(request) = request {
            if self.pending.contains_key(&request.request_id) {
                return vec![];
            }
            self.pending
                .insert(request.request_id.clone(), request.clone());
            return vec![AgentEvent::RequestOpened(request)];
        }
        let resolved = match harness {
            HarnessId::Codex if v["method"] == "serverRequest/resolved" => {
                v["params"].get("requestId").map(Value::to_string)
            }
            HarnessId::ClaudeCode if v["type"] == "control_cancel_request" => {
                string(&v["request_id"])
            }
            _ => None,
        };
        if let Some(id) = resolved
            && self.pending.remove(&id).is_some()
        {
            let mut events = self.resolved(id.clone());
            if harness == HarnessId::ClaudeCode {
                events.push(AgentEvent::Normalized(Box::new(
                    model::NormalizedEvent::root(model::Change::InteractionResolved {
                        id,
                        state: model::InteractionState::Cancelled,
                    }),
                )));
            }
            return events;
        }
        vec![]
    }
    fn resolved(&self, id: String) -> Vec<AgentEvent> {
        let mut events = vec![AgentEvent::RequestResolved { request_id: id }];
        if self.pending.is_empty() {
            events.push(super::codex::state(RunState::Running));
        }
        events
    }
    pub fn reply(&mut self, command: AgentCommand) -> Result<(Value, Vec<AgentEvent>)> {
        let id = match &command {
            AgentCommand::ReadContext(_) => anyhow::bail!("此操作需要读取会话上下文"),
            AgentCommand::Steer { .. } => anyhow::bail!("此请求不接受跟进消息"),
            AgentCommand::Interact { request_id, .. }
            | AgentCommand::Reply { request_id, .. }
            | AgentCommand::AnswerQuestions { request_id, .. }
            | AgentCommand::PermissionResponse { request_id, .. }
            | AgentCommand::QuestionResponse { request_id, .. } => request_id,
        };
        let r = self
            .pending
            .get(id)
            .context("Request is unknown or already resolved")?;
        let reply = match &command {
            AgentCommand::Steer { .. } | AgentCommand::ReadContext(_) => unreachable!(),
            AgentCommand::Interact { response, .. } => RequestReply::Success(r.interact(response)?),
            AgentCommand::Reply { reply, .. } => reply.clone(),
            AgentCommand::PermissionResponse { approved, .. } => {
                RequestReply::Success(r.permission(*approved)?)
            }
            AgentCommand::AnswerQuestions { answers, .. } => {
                let questions = r.questions().context("Request has no questions")?;
                anyhow::ensure!(
                    answers.len() == questions.len()
                        && questions
                            .iter()
                            .all(|q| r.question_key(q).is_some_and(|id| answers.contains_key(id))),
                    "Answers must match all question identifiers"
                );
                RequestReply::Success(r.answers(answers)?)
            }
            AgentCommand::QuestionResponse { answer, .. } => {
                let qs = r.questions().context("Request has no questions")?;
                anyhow::ensure!(qs.len() == 1, "Use AnswerQuestions for multiple questions");
                let key = r
                    .question_key(&qs[0])
                    .context("Question has no identifier")?;
                RequestReply::Success(
                    r.answers(&BTreeMap::from([(key.into(), vec![answer.clone()])]))?,
                )
            }
        };
        let build_mode = if r.is_claude_plan_review() {
            match &command {
                AgentCommand::Interact {
                    response: model::InteractionResponse::Choice(id),
                    ..
                } => ApprovalMode::from_build_choice(id),
                AgentCommand::PermissionResponse { approved: true, .. } => Some(ApprovalMode::Ask),
                _ => None,
            }
        } else {
            None
        };
        let wire = match (r.harness, reply) {
            (HarnessId::Codex, RequestReply::Success(result)) => {
                json!({"id":r.wire_id,"result":result})
            }
            (HarnessId::Codex, RequestReply::Error { code, message }) => {
                json!({"id":r.wire_id,"error":{"code":code,"message":message}})
            }
            (HarnessId::ClaudeCode, RequestReply::Success(response)) => {
                json!({"type":"control_response","response":{"subtype":"success","request_id":r.wire_id,"response":response}})
            }
            (HarnessId::ClaudeCode, RequestReply::Error { message, .. }) => {
                json!({"type":"control_response","response":{"subtype":"error","request_id":r.wire_id,"error":message}})
            }
            _ => anyhow::bail!("Response requires its registered harness adapter"),
        };
        let id = id.clone();
        // The transport publishes these events only after it writes the response.
        // An incoming cancellation also resolves the request, but carries no receipt.
        let receipt = match &command {
            AgentCommand::Interact { response, .. } if r.kind == RequestKind::Elicitation => {
                r.interaction().recordable_reply(response)
            }
            _ => None,
        };
        self.pending.remove(&id);
        let mut events = self.resolved(id.clone());
        if let Some(mode) = build_mode {
            events.insert(0, AgentEvent::SessionEdit(SessionEdit::PlanApproved(mode)));
        }
        if let Some(reply) = receipt {
            events.insert(
                0,
                AgentEvent::Normalized(Box::new(model::NormalizedEvent::root(
                    model::Change::InteractionReply { id, reply },
                ))),
            );
        }
        Ok((wire, events))
    }
}
impl HarnessRequest {
    pub(super) fn is_claude_plan_review(&self) -> bool {
        self.harness == HarnessId::ClaudeCode
            && self.method == "can_use_tool"
            && self.kind == RequestKind::Permission
            && self.params["tool_name"] == "ExitPlanMode"
    }

    fn approve_plan(&self, mode: ApprovalMode) -> Value {
        let mut reply = json!({
            "behavior":"allow",
            "updatedInput":self.params["input"],
            "updatedPermissions":[{"type":"setMode","mode":mode.claude_permission_mode(),"destination":"session"}]
        });
        if let Some(id) = self.params["tool_use_id"].as_str() {
            reply["toolUseID"] = json!(id);
        }
        reply
    }

    fn interact(&self, response: &model::InteractionResponse) -> Result<Value> {
        use model::{InteractionBody, InteractionResponse};
        let interaction = self.interaction();
        interaction.validate_response(response)?;
        match (response, &interaction.body) {
            (InteractionResponse::Answers(answers), InteractionBody::Questions(_)) => {
                self.answers(answers)
            }
            (InteractionResponse::Choice(id), InteractionBody::Permission { choices, .. }) => {
                anyhow::ensure!(
                    choices.iter().any(|c| c.id == *id),
                    "Decision is not available"
                );
                if self.is_claude_plan_review()
                    && let Some(mode) = ApprovalMode::from_build_choice(id)
                {
                    return Ok(self.approve_plan(mode));
                }
                match id.as_str() {
                    "approve" => self.permission(true),
                    "deny" => self.permission(false),
                    "approve_session" if self.method == "item/permissions/requestApproval" => {
                        Ok(json!({"permissions":self.params["permissions"], "scope":"session"}))
                    }
                    "approve_session" if self.harness == HarnessId::Codex => {
                        Ok(json!({"decision":"acceptForSession"}))
                    }
                    "cancel" if self.harness == HarnessId::Codex => {
                        Ok(json!({"decision":"cancel"}))
                    }
                    _ => anyhow::bail!("Unsupported decision"),
                }
            }
            (InteractionResponse::RevisePlan { note }, InteractionBody::Permission { .. })
                if self.harness == HarnessId::ClaudeCode && self.method == "can_use_tool" =>
            {
                Ok(
                    json!({"behavior":"deny","message":format!("Stay in plan mode and revise the plan as the user requested: {}", note.trim())}),
                )
            }
            (InteractionResponse::Form(data), InteractionBody::Form { url, .. }) => {
                Ok(self.form_reply("accept", url.is_none().then(|| json!(data))))
            }
            (InteractionResponse::Choice(id), InteractionBody::Form { .. }) => {
                Ok(self.form_reply(if id == "open" { "accept" } else { "decline" }, None))
            }
            (InteractionResponse::Cancel, InteractionBody::Form { .. }) => {
                Ok(self.form_reply("cancel", None))
            }
            (InteractionResponse::Cancel, InteractionBody::Permission { choices, .. }) => {
                if self.harness == HarnessId::Codex && choices.iter().any(|c| c.id == "cancel") {
                    Ok(json!({"decision":"cancel"}))
                } else if self.harness == HarnessId::ClaudeCode && interaction.can_revise_plan() {
                    Ok(json!({"behavior":"deny","message":"The user cancelled the plan approval."}))
                } else {
                    self.permission(false)
                }
            }
            _ => anyhow::bail!("Response does not match this interaction"),
        }
    }
    fn form_reply(&self, action: &str, content: Option<Value>) -> Value {
        if self.harness == HarnessId::Codex {
            return json!({"action":action,"content":content,"_meta":null});
        }
        let mut reply = json!({"action":action});
        if let Some(content) = content {
            reply["content"] = content;
        }
        reply
    }
    fn permission(&self, approved: bool) -> Result<Value> {
        anyhow::ensure!(
            self.kind == RequestKind::Permission,
            "Not a permission request"
        );
        Ok(match self.method.as_str() {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                json!({"decision":if approved { "accept" } else { "decline" }})
            }
            "execCommandApproval" | "applyPatchApproval" => {
                json!({"decision":if approved { "approved" } else { "denied" }})
            }
            "item/permissions/requestApproval" => {
                json!({"permissions":if approved { self.params["permissions"].clone() } else { json!({}) }, "scope":"turn"})
            }
            "can_use_tool" if approved && self.is_claude_plan_review() => {
                self.approve_plan(ApprovalMode::Ask)
            }
            "can_use_tool" if approved => {
                json!({"behavior":"allow","updatedInput":self.params["input"]})
            }
            "can_use_tool" if self.interaction().can_revise_plan() => {
                json!({"behavior":"deny","message":"Stay in plan mode and wait for the user's next message about the plan."})
            }
            "can_use_tool" => json!({"behavior":"deny","message":"Denied by user"}),
            _ => anyhow::bail!("Use a structured reply for {}", self.method),
        })
    }
    fn questions(&self) -> Option<&Vec<Value>> {
        match self.harness {
            HarnessId::Codex => self.params["questions"].as_array(),
            HarnessId::ClaudeCode => self.params["input"]["questions"].as_array(),
            _ => None,
        }
    }
    fn question_key<'a>(&self, q: &'a Value) -> Option<&'a str> {
        q[if self.harness == HarnessId::Codex {
            "id"
        } else {
            "question"
        }]
        .as_str()
    }
    fn answers(&self, answers: &BTreeMap<String, Vec<String>>) -> Result<Value> {
        anyhow::ensure!(
            self.kind == RequestKind::Questions,
            "Not a question request"
        );
        Ok(if self.harness == HarnessId::Codex {
            json!({"answers":answers.iter().map(|(k,v)| (k.clone(),json!({"answers":v}))).collect::<BTreeMap<_,_>>()})
        } else if answers.is_empty() {
            json!({"behavior":"deny","message":"The user skipped all questions."})
        } else {
            let mut input = self.params["input"].clone();
            input["answers"] = json!(
                answers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.join(", ")))
                    .collect::<BTreeMap<_, _>>()
            );
            json!({"behavior":"allow","updatedInput":input})
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observe(p: &mut PendingRequests, id: Value, method: &str, params: Value) -> String {
        let e = p.observe(
            HarnessId::Codex,
            &json!({"id":id,"method":method,"params":params}),
        );
        assert!(matches!(&e[0], AgentEvent::RequestOpened(_)));
        id.to_string()
    }
    #[test]
    fn confirmation_shows_the_actual_description_and_reports_each_explicit_decision() -> Result<()>
    {
        use model::{InteractionBody, InteractionResponse};
        let params = json!({"mode":"openai/userVerification","title":"Verify account",
            "description":"Confirm access for this device","serverName":"calendar"});
        for (response, action) in [
            (InteractionResponse::Form(BTreeMap::new()), "accept"),
            (InteractionResponse::Choice("decline".into()), "decline"),
            (InteractionResponse::Cancel, "cancel"),
        ] {
            let frame = json!({"method":"mcpServer/elicitation/request","id":99,"params":params});
            let mut pending = PendingRequests::default();
            let events = pending.observe(HarnessId::Codex, &frame);
            let [AgentEvent::RequestOpened(open)] = &events[..] else {
                panic!()
            };
            let interaction = open.interaction();
            assert_eq!(interaction.title, "Verify account");
            assert!(
                matches!(&interaction.body, InteractionBody::Form {message: Some(m),server:Some(s),fields,supported:true,url:None,..}
                if m == "Confirm access for this device" && s=="calendar" && fields.is_empty())
            );
            assert!(
                interaction
                    .validate_response(&InteractionResponse::Choice("open".into()))
                    .is_err()
            );
            let (wire, _) = pending.reply(AgentCommand::Interact {
                request_id: "99".into(),
                response,
            })?;
            assert_eq!(
                wire["result"],
                json!({"action":action,"_meta":null,"content": if action=="accept" {json!({})} else {Value::Null}})
            );
        }
        let too_many: serde_json::Map<_, _> = (0..101)
            .map(|i| (format!("field-{i}"), json!({"type":"boolean"})))
            .collect();
        for params in [
            json!({"mode":"openai/userVerification","description":""}),
            json!({"mode":"unknown","message":"Future request"}),
            json!({"mode":"form","requestedSchema":{"type":"object","properties":too_many}}),
            json!({"mode":"form","requestedSchema":{"type":"object","properties":{ "": {"type":"string"} }}}),
            json!({"mode":"form","requestedSchema":{"type":"object","properties":{"missing_items":{"type":"array"}}}}),
            json!({"mode":"form", "requestedSchema":{"type":"object","properties":{"field":{"type":"string","format":"unknown"}}}}),
        ] {
            let mut pending = PendingRequests::default();
            let id = observe(
                &mut pending,
                json!(9),
                "mcpServer/elicitation/request",
                params,
            );
            assert!(
                pending
                    .reply(AgentCommand::Interact {
                        request_id: id.clone(),
                        response: InteractionResponse::Form(BTreeMap::new())
                    })
                    .is_err()
            );
            assert!(
                pending
                    .reply(AgentCommand::Interact {
                        request_id: id,
                        response: InteractionResponse::Choice("decline".into())
                    })
                    .is_ok()
            );
        }
        Ok(())
    }

    #[test]
    fn generic_interactions_validate_choices_and_forms_before_writing() {
        use model::InteractionResponse;
        let mut p = PendingRequests::default();
        let id = observe(
            &mut p,
            json!(1),
            "item/commandExecution/requestApproval",
            json!({"availableDecisions":["accept","decline"]}),
        );
        assert!(
            p.reply(AgentCommand::Interact {
                request_id: id.clone(),
                response: InteractionResponse::Choice("approve_session".into())
            })
            .is_err()
        );
        let (wire, _) = p
            .reply(AgentCommand::Interact {
                request_id: id,
                response: InteractionResponse::Choice("approve".into()),
            })
            .unwrap();
        assert_eq!(wire["result"]["decision"], "accept");
        p.observe(HarnessId::ClaudeCode,&json!({"type":"control_request","request_id":"form","request":{"subtype":"elicitation","requested_schema":{"type":"object","required":["n"],"properties":{"n":{"type":"integer","minimum":1,"maximum":3}}}}}));
        for data in [
            BTreeMap::new(),
            BTreeMap::from([("n".into(), json!(4))]),
            BTreeMap::from([("n".into(), json!("2"))]),
        ] {
            assert!(
                p.reply(AgentCommand::Interact {
                    request_id: "form".into(),
                    response: InteractionResponse::Form(data)
                })
                .is_err()
            );
        }
        let (wire, _) = p
            .reply(AgentCommand::Interact {
                request_id: "form".into(),
                response: InteractionResponse::Form(BTreeMap::from([("n".into(), json!(2))])),
            })
            .unwrap();
        assert_eq!(wire["response"]["response"]["content"], json!({"n":2}));
    }

    #[test]
    fn link_requests_send_native_accept_decline_or_cancel_and_keep_unsafe_links_pending() {
        use model::InteractionResponse;
        for h in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let respond = |url: &str, response| {
                let mut pending = PendingRequests::default();
                let params =
                    json!({"mode":"url","message":"Sign in","url":url,"subtype":"elicitation"});
                let frame = if h == HarnessId::Codex {
                    json!({"id":1,"method":"mcpServer/elicitation/request","params":params})
                } else {
                    json!({"type":"control_request","request_id":"1","request":params})
                };
                pending.observe(h, &frame);
                let (wire, _) = pending.reply(AgentCommand::Interact {
                    request_id: "1".into(),
                    response,
                })?;
                Ok::<_, anyhow::Error>(if h == HarnessId::Codex {
                    wire["result"].clone()
                } else {
                    wire["response"]["response"].clone()
                })
            };
            for (response, action) in [
                (InteractionResponse::Choice("open".into()), "accept"),
                (InteractionResponse::Choice("decline".into()), "decline"),
                (InteractionResponse::Cancel, "cancel"),
            ] {
                assert_eq!(
                    respond("https://example.com", response).unwrap(),
                    if h == HarnessId::Codex {
                        json!({"action":action,"content":null,"_meta":null})
                    } else {
                        json!({"action":action})
                    }
                );
            }
            assert!(
                respond(
                    "file:///private",
                    InteractionResponse::Choice("open".into())
                )
                .is_err()
            );
            assert!(respond("custom:open", InteractionResponse::Form(BTreeMap::new())).is_err());
        }
    }

    #[test]
    fn unsupported_schema_is_explicit_and_cancellation_never_approves() {
        let mut p = PendingRequests::default();
        let id = observe(
            &mut p,
            json!(2),
            "mcpServer/elicitation/request",
            json!({"requestedSchema":{"type":"object","oneOf":[{},{}]}}),
        );
        assert!(
            p.reply(AgentCommand::Interact {
                request_id: id.clone(),
                response: model::InteractionResponse::Form(BTreeMap::new())
            })
            .is_err()
        );
        let (wire, _) = p
            .reply(AgentCommand::Interact {
                request_id: id,
                response: model::InteractionResponse::Cancel,
            })
            .unwrap();
        assert_eq!(wire["result"]["action"], "cancel");
    }

    #[test]
    fn numeric_and_string_ids_cannot_collide_and_replies_can_arrive_out_of_order() {
        let mut p = PendingRequests::default();
        let number = observe(
            &mut p,
            json!(1),
            "item/fileChange/requestApproval",
            json!({}),
        );
        let string = observe(
            &mut p,
            json!("1"),
            "item/commandExecution/requestApproval",
            json!({}),
        );
        let (wire, e) = p
            .reply(AgentCommand::PermissionResponse {
                request_id: string,
                approved: false,
            })
            .unwrap();
        assert_eq!(wire, json!({"id":"1","result":{"decision":"decline"}}));
        assert_eq!(e.len(), 1);
        let (wire, e) = p
            .reply(AgentCommand::PermissionResponse {
                request_id: number.clone(),
                approved: true,
            })
            .unwrap();
        assert_eq!(wire, json!({"id":1,"result":{"decision":"accept"}}));
        assert_eq!(e.len(), 2);
        assert!(
            p.reply(AgentCommand::PermissionResponse {
                request_id: number,
                approved: true
            })
            .is_err()
        );
    }
    #[test]
    fn multiple_questions_keep_each_answer_and_reject_incomplete_response() {
        let mut p = PendingRequests::default();
        let id = observe(
            &mut p,
            json!(2),
            "item/tool/requestUserInput",
            json!({"questions":[{"id":"a"},{"id":"b"}]}),
        );
        assert!(
            p.reply(AgentCommand::QuestionResponse {
                request_id: id.clone(),
                answer: "x".into()
            })
            .is_err()
        );
        let (wire, _) = p
            .reply(AgentCommand::AnswerQuestions {
                request_id: id,
                answers: BTreeMap::from([
                    ("a".into(), vec!["x".into(), "y".into()]),
                    ("b".into(), vec!["z".into()]),
                ]),
            })
            .unwrap();
        assert_eq!(
            wire["result"],
            json!({"answers":{"a":{"answers":["x","y"]},"b":{"answers":["z"]}}})
        );
    }
    #[test]
    fn grant_scope_matches_the_label_of_the_selected_permission_option() {
        let permissions = json!({"fileSystem":{"read":["/requested"]}});
        for (choice, scope) in [("approve", "turn"), ("approve_session", "session")] {
            let mut p = PendingRequests::default();
            let id = observe(
                &mut p,
                json!(7),
                "item/permissions/requestApproval",
                json!({"permissions":permissions}),
            );
            let (wire, _) = p
                .reply(AgentCommand::Interact {
                    request_id: id,
                    response: model::InteractionResponse::Choice(choice.into()),
                })
                .unwrap();
            assert_eq!(
                wire["result"],
                json!({"scope":scope,"permissions":permissions})
            );
        }
    }

    #[test]
    fn permission_profiles_and_legacy_approvals_use_their_own_wire_shapes() {
        for (method, result) in [
            (
                "item/permissions/requestApproval",
                json!({"permissions":{},"scope":"turn"}),
            ),
            ("execCommandApproval", json!({"decision":"denied"})),
            ("applyPatchApproval", json!({"decision":"denied"})),
        ] {
            let mut p = PendingRequests::default();
            let id = observe(
                &mut p,
                json!(1),
                method,
                json!({"permissions":{"network":{"enabled":true}}}),
            );
            let (v, _) = p
                .reply(AgentCommand::PermissionResponse {
                    request_id: id,
                    approved: false,
                })
                .unwrap();
            assert_eq!(v["result"], result);
        }
    }
    #[test]
    fn all_server_requests_support_lossless_structured_success_or_error_replies() {
        let inventory: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/event-inventory.json"))
                .unwrap();
        for method in inventory["codex_requests"].as_array().unwrap() {
            let mut p = PendingRequests::default();
            let id = observe(
                &mut p,
                json!("req"),
                method.as_str().unwrap(),
                json!({"x":1}),
            );
            let (wire, _) = p
                .reply(AgentCommand::Reply {
                    request_id: id,
                    reply: RequestReply::Success(json!({"content":[1],"success":true})),
                })
                .unwrap();
            assert_eq!(
                wire,
                json!({"id":"req","result":{"content":[1],"success":true}})
            );
        }
    }
    #[test]
    fn resolved_requests_reject_late_answers_and_unknown_methods_remain_answerable() {
        let mut p = PendingRequests::default();
        let id = observe(&mut p, json!(3), "future/request", json!({}));
        let e = p.observe(
            HarnessId::Codex,
            &json!({"method":"serverRequest/resolved","params":{"requestId":3}}),
        );
        assert_eq!(e.len(), 2);
        assert!(
            p.reply(AgentCommand::Reply {
                request_id: id,
                reply: RequestReply::Success(json!({}))
            })
            .is_err()
        );
        let id = observe(&mut p, json!(4), "future/request", json!({}));
        let (v, _) = p
            .reply(AgentCommand::Reply {
                request_id: id,
                reply: RequestReply::Error {
                    code: -32601,
                    message: "unsupported".into(),
                },
            })
            .unwrap();
        assert_eq!(v["error"]["code"], -32601);
    }
    #[test]
    fn claude_question_permission_and_cancel_round_trip() {
        let mut p = PendingRequests::default();
        p.observe(HarnessId::ClaudeCode,&json!({"type":"control_request","request_id":"q","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Which?","options":[1,2]}]}}}));
        let (v, _) = p
            .reply(AgentCommand::QuestionResponse {
                request_id: "q".into(),
                answer: "one".into(),
            })
            .unwrap();
        assert_eq!(
            v["response"]["response"]["updatedInput"]["answers"],
            json!({"Which?":"one"})
        );
        assert_eq!(v["response"]["request_id"], "q");
        p.observe(HarnessId::ClaudeCode,&json!({"type":"control_request","request_id":"p","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"}}}));
        let (v, _) = p
            .reply(AgentCommand::PermissionResponse {
                request_id: "p".into(),
                approved: true,
            })
            .unwrap();
        assert_eq!(
            v["response"]["response"],
            json!({"behavior":"allow","updatedInput":{"command":"pwd"}})
        );
        p.observe(
            HarnessId::ClaudeCode,
            &json!({"type":"control_request","request_id":"c","request":{"subtype":"elicitation"}}),
        );
        let cancelled = p.observe(
            HarnessId::ClaudeCode,
            &json!({"type":"control_cancel_request","request_id":"c"}),
        );
        assert!(cancelled.iter().any(|e|matches!(e,AgentEvent::Normalized(e) if matches!(e.change,model::Change::InteractionResolved{state:model::InteractionState::Cancelled,..}))));
        assert!(p.pending.is_empty());
    }

    #[test]
    fn claude_plan_feedback_denies_the_exit_without_rewriting_the_plan() {
        let mut pending = PendingRequests::default();
        let open = |requests: &mut PendingRequests, id, tool| {
            requests.observe(HarnessId::ClaudeCode, &json!({
                "type":"control_request", "request_id":id,
                "request":{"subtype":"can_use_tool","tool_name":tool,"input":{"plan":"Original plan"}}
            }));
        };
        let respond = |requests: &mut PendingRequests, id: &str, response| {
            requests.reply(AgentCommand::Interact {
                request_id: id.into(),
                response,
            })
        };
        let feedback = model::InteractionResponse::RevisePlan {
            note: "  Cover test failures  ".into(),
        };
        open(&mut pending, "not-a-plan", "Bash");
        assert!(respond(&mut pending, "not-a-plan", feedback.clone()).is_err());
        open(&mut pending, "plan", "ExitPlanMode");
        assert!(
            respond(
                &mut pending,
                "plan",
                model::InteractionResponse::RevisePlan { note: "  ".into() }
            )
            .is_err()
        );
        let interaction = pending.pending["plan"].interaction();
        assert_eq!(
            interaction.recordable_reply(&feedback),
            Some(model::InteractionReply::RevisePlan {
                note: "Cover test failures".into()
            })
        );
        let (wire, _) = respond(&mut pending, "plan", feedback).unwrap();
        assert_eq!(wire["response"]["request_id"], "plan");
        let decision = &wire["response"]["response"];
        assert_eq!(decision["behavior"], "deny");
        assert!(
            decision["message"]
                .as_str()
                .unwrap()
                .ends_with("Cover test failures")
        );
        assert!(decision.get("updatedInput").is_none());

        open(&mut pending, "no-note", "ExitPlanMode");
        let (wire, _) = respond(
            &mut pending,
            "no-note",
            model::InteractionResponse::Choice("deny".into()),
        )
        .unwrap();
        assert!(
            wire["response"]["response"]["message"]
                .as_str()
                .unwrap()
                .contains("next message")
        );
    }
}
