//! Keep native command turns on the same event, approval and cancellation stream as prompts.
use super::*;
use crate::harness::model::{Change, ContentBlock, MessagePhase, MessageView, NormalizedEvent};

async fn answer(session: &CodexSession<'_>, text: String) -> Result<bool> {
    let message = MessageView {
        id: "command-answer".into(),
        phase: Some(MessagePhase::FinalAnswer),
        role: crate::Role::Assistant,
        blocks: vec![ContentBlock::text(text)],
        state: RunState::Completed,
        final_: true,
    };
    session
        .tx
        .send(AgentEvent::Normalized(Box::new(NormalizedEvent::root(
            Change::Message(message),
        ))))
        .await?;
    Ok(true)
}

fn turn_settings(req: &AgentRequest, thread: &Value, id: &str) -> Value {
    let model = req
        .model
        .as_deref()
        .filter(|x| !x.is_empty() && *x != "default");
    let effort = req.reasoning.as_deref().filter(|x| *x != "default");
    let permissions = crate::harness::approval::codex_policy(&req.config);
    let mut params = json!({"threadId":id,"model":model,"effort":effort,
        "approvalPolicy":permissions.policy,"approvalsReviewer":permissions.reviewer,
        "sandboxPolicy":permissions.sandbox_policy});
    if let Some(tier) = catalog::selected_service_tier(&req.config) {
        params["serviceTier"] = json!(tier);
    }
    if let Some(ConfigValue::Bool(plan)) = req.config.get("plan_mode")
        && let Some(model) = model.or(thread["model"].as_str())
    {
        params["collaborationMode"] = json!({"mode":if *plan {"plan"} else {"default"}, "settings":{"model":model,"reasoning_effort":effort,"developer_instructions":null}});
    }
    params
}

async fn mcp_status(session: &mut CodexSession<'_>, rpc: &mut Rpc, id: &str) -> Result<String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let data = session
            .call(
                rpc,
                "mcpServerStatus/list",
                json!({"threadId":id,"cursor":cursor,"detail":"toolsAndAuthOnly"}),
            )
            .await?;
        for server in data["data"].as_array().context("缺少 MCP 服务列表")? {
            if let Some(name) = server["name"].as_str() {
                let count = server["tools"].as_object().map_or(0, |tools| tools.len());
                let status = server["runtimeStatus"].as_str().unwrap_or("");
                names.push(
                    format!("- {name} · {count} 个工具 {status}")
                        .trim_end()
                        .to_owned(),
                );
            }
        }
        cursor = data["nextCursor"].clone();
        if !cursor.as_str().is_some_and(|s| seen.insert(s.to_owned())) {
            break;
        }
    }
    Ok(if names.is_empty() {
        "当前会话没有 MCP 服务".into()
    } else {
        names.join("\n")
    })
}

/// True when this command finished without waiting for a turn.
pub(in crate::harness) async fn start(
    session: &mut CodexSession<'_>,
    rpc: &mut Rpc,
    req: &AgentRequest,
    thread: &Value,
    id: &str,
) -> Result<bool> {
    let prompt = req
        .prompt
        .get(req.history_prefix_len..)
        .context("无效的会话历史范围")?;
    let mut params = turn_settings(req, thread, id);
    let mut input = None;
    let mut delivers_history = true;
    if let Some((cmd, rest)) = parse(prompt) {
        let usage = || {
            format!(
                "用法 `/{cmd} {}`",
                BUILTINS
                    .iter()
                    .find(|entry| entry.0 == cmd)
                    .map(|entry| entry.2)
                    .unwrap_or("")
            )
            .replace(" `", "`")
        };
        match cmd {
            "status" => {
                let model = thread["model"]
                    .as_str()
                    .or(req.model.as_deref())
                    .unwrap_or("默认");
                let permission = crate::harness::approval::ApprovalMode::configured(
                    HarnessId::Codex,
                    &req.config,
                )
                .label();
                let text = format!(
                    "模型　{model}\n\n推理强度　{}\n\n权限　{permission}\n\n工作目录　`{}`",
                    req.reasoning.as_deref().unwrap_or("默认"),
                    req.working_directory.display()
                );
                return answer(session, text).await;
            }
            "rename" if !rest.is_empty() => {
                session
                    .call(rpc, "thread/name/set", json!({"threadId":id,"name":rest}))
                    .await?;
                session
                    .tx
                    .send(AgentEvent::SessionEdit(SessionEdit::Title(rest.into())))
                    .await?;
                return answer(session, format!("会话已重命名为 {rest}")).await;
            }
            "plan" if rest.is_empty() => {
                let on = req.config.get("plan_mode") != Some(&ConfigValue::Bool(true));
                session
                    .tx
                    .send(AgentEvent::SessionEdit(SessionEdit::PlanMode(on)))
                    .await?;
                return answer(
                    session,
                    if on {
                        "已启用计划模式"
                    } else {
                        "已退出计划模式"
                    }
                    .into(),
                )
                .await;
            }
            "skills" => {
                let data = session
                    .call(rpc, "skills/list", json!({"cwds":[req.working_directory]}))
                    .await?;
                let lines = skill_entries(&data)?
                    .into_iter()
                    .filter_map(|s| {
                        Some(format!(
                            "- {}　{}",
                            s["name"].as_str()?,
                            skill_description(s)
                        ))
                    })
                    .collect::<Vec<_>>();
                return answer(
                    session,
                    if lines.is_empty() {
                        "当前项目没有可用技能".into()
                    } else {
                        lines.join("\n")
                    },
                )
                .await;
            }
            "mcp" if rest.is_empty() || rest.eq_ignore_ascii_case("reconnect") => {
                if !rest.is_empty() {
                    session
                        .call(rpc, "config/mcpServer/reload", json!({}))
                        .await?;
                }
                let text = mcp_status(session, rpc, id).await?;
                return answer(session, text).await;
            }
            "review" | "review-branch" | "review-commit" | "compact" | "goal" => {
                if matches!(cmd, "review-branch" | "review-commit" | "goal") && rest.is_empty() {
                    return answer(session, usage()).await;
                }
                if cmd == "goal" && rest.encode_utf16().count() > 4000 {
                    return answer(session, "目标最多可输入 4000 个字符".into()).await;
                }
                if cmd == "goal" && rest.eq_ignore_ascii_case("clear") {
                    session
                        .call(rpc, "thread/goal/clear", json!({"threadId":id}))
                        .await?;
                    return answer(session, "已清除目标".into()).await;
                }
                if cmd == "goal" && rest.eq_ignore_ascii_case("pause") {
                    session
                        .call(
                            rpc,
                            "thread/goal/set",
                            json!({"threadId":id,"status":"paused"}),
                        )
                        .await?;
                    return answer(session, "目标已暂停".into()).await;
                }
                session
                    .call(rpc, "thread/settings/update", params.clone())
                    .await?;
                if cmd == "compact" {
                    session
                        .call(rpc, "thread/compact/start", json!({"threadId":id}))
                        .await?;
                    return Ok(false);
                }
                if cmd != "goal" {
                    let target = match cmd {
                        "review-branch" => json!({"type":"baseBranch","branch":rest}),
                        "review-commit" => json!({"type":"commit","sha":rest,"title":null}),
                        _ if rest.is_empty() => json!({"type":"uncommittedChanges"}),
                        _ => json!({"type":"custom","instructions":rest}),
                    };
                    let turn = session
                        .call(
                            rpc,
                            "review/start",
                            json!({"threadId":id,"target":target,"delivery":"inline"}),
                        )
                        .await?;
                    session.turn_id =
                        protocol::string(&turn["turn"]["id"]).or(session.turn_id.take());
                    return Ok(false);
                }
                let mut goal = json!({"threadId":id,"status":"active"});
                if !rest.eq_ignore_ascii_case("resume") {
                    goal["objective"] = json!(rest);
                }
                session.call(rpc, "thread/goal/set", goal).await?;
                // Some servers announce an active thread before they publish the
                // goal turn. Do not race such a turn with a second turn/start.
                let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
                while session.turn_id.is_none() && session.completed.is_none() {
                    let wire = if session.thread_active {
                        session.receive(rpc).await?
                    } else {
                        match tokio::time::timeout_at(deadline, session.receive(rpc)).await {
                            Ok(frame) => frame?,
                            Err(_) => break,
                        }
                    };
                    session.dispatch(&wire).await?;
                }
                if session.turn_id.is_some() || session.completed.is_some() {
                    return Ok(false);
                }
                delivers_history = false;
                input = Some(
                    json!([{"type":"text","text":"Continue working toward the active goal."}]),
                );
            }
            name if name.starts_with('$') => {
                let name = &name[1..];
                let data = session
                    .call(rpc, "skills/list", json!({"cwds":[req.working_directory]}))
                    .await?;
                let skill = skill_entries(&data)?
                    .into_iter()
                    .find(|s| s["name"] == name)
                    .context("此技能在当前工作目录中不可用")?;
                let path = skill["path"].as_str().context("缺少技能路径")?;
                let history = &req.prompt[..req.history_prefix_len];
                let mut blocks = input::NativeInput::Codex
                    .content(&format!("{history}{rest}"), &req.attachments)?;
                blocks
                    .as_array_mut()
                    .context("无效的技能输入")?
                    .push(json!({"type":"skill","name":name,"path":path}));
                input = Some(blocks);
            }
            _ => return answer(session, usage()).await,
        }
    }
    params["input"] = match input {
        Some(input) => input,
        None => input::NativeInput::Codex.encode(req)?,
    };
    session.planning = params["collaborationMode"]["mode"] == "plan";
    let turn = session.call(rpc, "turn/start", params).await?;
    if delivers_history && req.history_prefix_len > 0 {
        session
            .tx
            .send(AgentEvent::SessionEdit(SessionEdit::HistoryDelivered))
            .await?;
    }
    session.turn_id = protocol::string(&turn["turn"]["id"]).or(session.turn_id.take());
    Ok(false)
}
