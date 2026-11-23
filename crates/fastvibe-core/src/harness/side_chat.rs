//! A side answer has its own process, cancellation handle and output channel.
use super::*;
use crate::session::Role;
use anyhow::ensure;

const INSTRUCTIONS: &str = "Answer only the new side question. The main conversation and earlier questions are reference material. Never execute a pending or interrupted instruction, modify state, or contact other agents. Prefer the supplied context. If the question requires changes, explain what to ask in the main conversation.";
pub const ANSWER_LIMIT: usize = 100_000;

#[derive(Debug)]
pub struct SideQuestion {
    pub directory: PathBuf,
    pub parent: Option<String>,
    pub model: String,
    pub question: String,
    pub conversation: String,
    pub previous: Vec<(String, String)>,
}

pub(crate) fn clipped(value: &str, limit: usize) -> &str {
    let mut used = 0;
    for (pos, ch) in value.char_indices() {
        used += ch.len_utf16();
        if used > limit {
            return &value[..pos];
        }
    }
    value
}

impl SideQuestion {
    pub(super) fn command(&self, id: HarnessId, exe: &str) -> Command {
        let mut cmd = Command::new(exe);
        cmd.current_dir(&self.directory);
        if id == HarnessId::Codex {
            cmd.arg("app-server");
        } else {
            cmd.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--tools",
                "",
                "--strict-mcp-config",
                "--disable-slash-commands",
            ]);
            if let Some(parent) = &self.parent {
                cmd.args(["--resume", parent, "--fork-session"]);
            }
            if !self.model.is_empty() && self.model != "default" {
                cmd.args(["--model", &self.model]);
            }
        }
        cmd
    }

    fn prompt(&self, previous: bool) -> String {
        let mut parts = Vec::new();
        if !self.conversation.is_empty() {
            parts.push(format!("Main conversation excerpt:\n{}", self.conversation));
        }
        if previous && !self.previous.is_empty() {
            let history = self
                .previous
                .iter()
                .map(|(q, a)| format!("Q: {q}\nA: {a}"))
                .collect::<Vec<_>>();
            parts.push(format!(
                "Previous side questions:\n{}",
                history.join("\n\n")
            ));
        }
        parts.push(format!(
            "The main session continues independently. Answer this side question only:\n{}",
            self.question
        ));
        parts.join("\n\n")
    }

    pub(super) async fn run(
        &self,
        id: HarnessId,
        rpc: &mut Rpc,
        tx: &async_channel::Sender<AgentEvent>,
    ) -> Result<(RunState, Option<String>)> {
        if id == HarnessId::Codex {
            self.codex(rpc, tx).await?;
        } else {
            self.claude(rpc, tx).await?;
        }
        Ok((RunState::Completed, None))
    }

    async fn codex(&self, rpc: &mut Rpc, tx: &async_channel::Sender<AgentEvent>) -> Result<()> {
        rpc.call_with_policy("initialize",json!({"clientInfo":{"name":"fastvibe","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),true).await?;
        rpc.send(json!({"method":"initialized"})).await?;
        let mut params = json!({"cwd": self.directory, "approvalPolicy":"never","sandbox":"read-only","ephemeral":true,"developerInstructions":INSTRUCTIONS,
            "config":{"features.multi_agent":false,"features.apps":false,"web_search":"disabled","mcp_servers":{}}});
        if !self.model.is_empty() && self.model != "default" {
            params["model"] = json!(self.model);
        }
        let method = if let Some(parent) = &self.parent {
            params["threadId"] = json!(parent);
            params["excludeTurns"] = json!(true);
            "thread/fork"
        } else {
            "thread/start"
        };
        let thread = rpc.call_with_policy(method, params, true).await?;
        let id = thread["thread"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("侧聊缺少独立会话")?;
        ensure!(Some(id) != self.parent.as_deref(), "侧聊需要独立会话");
        let started = rpc
            .call_with_policy(
                "turn/start",
                json!({"threadId":id,"input":[{"type":"text","text":self.prompt(true)}]}),
                true,
            )
            .await?;
        let turn = started["turn"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("侧聊缺少轮次标识")?;
        let mut blocks: Vec<(String, String)> = Vec::new();
        loop {
            let frame = rpc.next().await?;
            let Some(method) = frame["method"].as_str() else {
                continue;
            };
            if frame.get("id").is_some() {
                rpc.decline(&frame).await?;
                continue;
            }
            let p = &frame["params"];
            if p["threadId"] != id {
                continue;
            }
            if method == "turn/completed" && p["turn"]["id"] == turn {
                ensure!(
                    p["turn"]["status"] == "completed",
                    "{}",
                    p["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or("侧聊未完成")
                );
                ensure!(
                    blocks.iter().any(|(_, x)| !x.trim().is_empty()),
                    "侧聊没有返回回答"
                );
                return Ok(());
            }
            if p["turnId"] != turn {
                continue;
            }
            if method == "item/started"
                && let Some(title) = step_title(&p["item"])
            {
                tx.send(AgentEvent::Notice {
                    retry: None,
                    level: NoticeLevel::Info,
                    text: title,
                })
                .await?;
            } else if method == "thread/tokenUsage/updated"
                && let Some(last) = p["tokenUsage"].get("last")
            {
                tx.send(codex::usage(last, None)).await?;
            }
            let snapshot;
            let (Some(key), Some(piece), append) = (match method {
                "item/agentMessage/delta" => (p["itemId"].as_str(), p["delta"].as_str(), true),
                "item/completed" if p["item"]["type"] == "agentMessage" => {
                    let item = &p["item"];
                    snapshot = codex::agent_text(item);
                    let present = item["text"].is_string() || !snapshot.is_empty();
                    (
                        item["id"].as_str(),
                        present.then_some(snapshot.as_ref()),
                        false,
                    )
                }
                _ => continue,
            }) else {
                continue;
            };
            let i = blocks
                .iter()
                .position(|(k, _)| k == key)
                .unwrap_or_else(|| {
                    blocks.push((key.to_owned(), String::new()));
                    blocks.len() - 1
                });
            if !append {
                blocks[i].1.clear();
            }
            let used: usize = blocks.iter().map(|(_, s)| s.encode_utf16().count()).sum();
            blocks[i]
                .1
                .push_str(clipped(piece, ANSWER_LIMIT.saturating_sub(used)));
            let answer = blocks
                .iter()
                .filter(|(_, s)| !s.is_empty())
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            publish(tx, &answer).await?;
        }
    }

    async fn claude(&self, rpc: &mut Rpc, tx: &async_channel::Sender<AgentEvent>) -> Result<()> {
        rpc.send(commands::claude_initialize()).await?;
        let request_id = uuid::Uuid::new_v4().to_string();
        let mut sent = false;
        loop {
            let frame = rpc.next().await?;
            if frame["type"] == "control_request" {
                rpc.send(json!({"type":"control_response","response":{"subtype":"error","request_id":frame["request_id"],"error":"Tools are unavailable in side chat"}})).await?;
                continue;
            }
            if frame["type"] != "control_response" {
                continue;
            }
            let r = &frame["response"];
            if !sent && r["request_id"] == "fastvibe-initialize" {
                ensure!(
                    r["subtype"] == "success",
                    "{}",
                    r["error"].as_str().unwrap_or("侧聊初始化失败")
                );
                let history = self
                    .previous
                    .iter()
                    .map(|(q, a)| json!({"question":q,"response":a}))
                    .collect::<Vec<_>>();
                rpc.send(json!({"type":"control_request","request_id":request_id,"request":{"subtype":"side_question","question":self.prompt(false),"history":history}})).await?;
                sent = true;
            } else if sent && r["request_id"] == request_id {
                ensure!(
                    r["subtype"] == "success",
                    "{}",
                    r["error"].as_str().unwrap_or("当前版本未能回答侧聊")
                );
                let data = &r["response"];
                let text = data["response"].as_str().unwrap_or_default();
                ensure!(
                    data["synthetic"] != true && !text.trim().is_empty(),
                    "侧聊没有返回回答"
                );
                return publish(tx, text).await;
            }
        }
    }
}

fn step_title(item: &Value) -> Option<String> {
    let action = &item["commandActions"][0];
    let (label, text) = match item["type"].as_str()? {
        "commandExecution" => match action["type"].as_str() {
            Some("read") => ("读取", action["name"].as_str()),
            Some("listFiles") => ("查看目录", action["path"].as_str()),
            Some("search") => ("搜索", action["query"].as_str()),
            _ => ("运行", item["command"].as_str()),
        },
        "webSearch" => ("搜索", item["query"].as_str()),
        "mcpToolCall" => ("调用工具", item["tool"].as_str()),
        _ => return None,
    };
    Some(
        format!("{label} {}", clipped(text.unwrap_or_default(), 180))
            .trim_end()
            .to_owned(),
    )
}

async fn publish(tx: &async_channel::Sender<AgentEvent>, answer: &str) -> Result<()> {
    tx.send(AgentEvent::MessageUpsert {
        key: "side-answer".into(),
        role: Role::Assistant,
        kind: ContentKind::Text,
        text: clipped(answer, ANSWER_LIMIT).into(),
        append: false,
        final_: false,
        state: RunState::Running,
    })
    .await?;
    Ok(())
}
