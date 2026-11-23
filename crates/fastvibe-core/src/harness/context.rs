//! Read the context that the current model will see without sending another user message.
use super::*;
use crate::session::{Session, SessionBinding};
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextSource {
    pub session: Uuid,
    pub binding: SessionBinding,
    pub directory: PathBuf,
    pub model: String,
}

impl ContextSource {
    pub fn of(session: &Session) -> Option<Self> {
        let binding = session.binding.as_ref()?;
        (binding.harness == session.harness && !binding.remote_id.is_empty()).then(|| Self {
            session: session.id,
            binding: binding.clone(),
            directory: session.working_directory.clone(),
            model: session.model.clone(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextItem {
    pub name: String,
    pub detail: Option<String>,
    pub tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextPart {
    pub name: String,
    /// Some reports supply a list with no corresponding measured category.
    pub tokens: Option<u64>,
    pub items: Vec<ContextItem>,
}

/// Presentation order shared by native reports and saved breakdowns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContextCategory {
    Messages,
    MemoryFiles,
    SystemTools,
    McpTools,
    SystemPrompt,
    Skills,
    McpInstructions,
    Other,
    AutoCompact,
    Free,
}

impl ContextPart {
    pub fn category(&self) -> ContextCategory {
        use ContextCategory::*;
        match self.name.to_ascii_lowercase().as_str() {
            "messages" => Messages,
            "memory files" => MemoryFiles,
            "system tools" => SystemTools,
            "mcp tools" => McpTools,
            "system prompt" => SystemPrompt,
            "skills" => Skills,
            "mcp server instructions" => McpInstructions,
            "autocompact buffer" => AutoCompact,
            "free space" => Free,
            _ => Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextReport {
    pub model: Option<String>,
    pub used: u64,
    pub window: u64,
    pub parts: Vec<ContextPart>,
}

impl ContextReport {
    fn decode(answer: &Value, cwd: &Path) -> Result<Self> {
        let mut parts = Vec::new();
        for part in answer["categories"]
            .as_array()
            .context("上下文报告缺少分类")?
        {
            if part["isDeferred"] == true {
                continue;
            }
            let name = part["name"].as_str().context("上下文分类缺少名称")?;
            parts.push(ContextPart {
                name: name.into(),
                tokens: Some(part["tokens"].as_u64().context("上下文分类缺少用量")?),
                items: Vec::new(),
            });
        }
        for (category, rows, label, detail) in [
            ("MCP Tools", &answer["mcpTools"], "name", "serverName"),
            ("Custom Agents", &answer["agents"], "agentType", "source"),
            ("Memory Files", &answer["memoryFiles"], "path", ""),
            ("Skills", &answer["skills"]["skillFrontmatter"], "name", ""),
        ] {
            let items = rows
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    if item["isLoaded"] == false {
                        return None;
                    }
                    let raw = item[label].as_str()?;
                    let name = if label == "path" {
                        let path = Path::new(raw);
                        if let Ok(local) = path.strip_prefix(cwd) {
                            local.to_string_lossy().into_owned()
                        } else if let Some(local) =
                            std::env::home_dir().and_then(|h| path.strip_prefix(h).ok())
                        {
                            format!("~/{}", local.display())
                        } else {
                            raw.to_owned()
                        }
                    } else {
                        raw.to_owned()
                    };
                    Some(ContextItem {
                        name,
                        detail: item[detail].as_str().map(str::to_owned),
                        tokens: item["tokens"].as_u64()?,
                    })
                })
                .collect::<Vec<_>>();
            if items.is_empty() {
                continue;
            }
            if let Some(part) = parts
                .iter_mut()
                .find(|p| p.name.eq_ignore_ascii_case(category))
            {
                part.items = items;
            } else {
                parts.push(ContextPart {
                    name: category.into(),
                    tokens: None,
                    items,
                });
            }
        }
        // Keep the fixed costs after the four named sources and both capacity rows at the end.
        parts.sort_by_key(|p| (p.tokens.is_none(), p.tokens.map(|_| p.category())));
        let window = answer["rawMaxTokens"]
            .as_u64()
            .filter(|n| *n > 0)
            .or_else(|| answer["maxTokens"].as_u64().filter(|n| *n > 0))
            .context("上下文报告缺少窗口大小")?;
        Ok(Self {
            used: answer["totalTokens"]
                .as_u64()
                .context("上下文报告缺少总用量")?,
            window,
            parts,
            model: answer["model"].as_str().map(str::to_owned),
        })
    }
}

pub type ContextResult = async_channel::Receiver<Result<ContextReport, String>>;

#[derive(Clone, Debug)]
pub struct ContextQuery(async_channel::Sender<Result<ContextReport, String>>);
impl PartialEq for ContextQuery {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }
}
impl Eq for ContextQuery {}

fn wire_request(id: &str) -> Value {
    json!({"type":"control_request","request_id":id,"request":{"subtype":"get_context_usage","detail":"summary"}})
}

const TIMEOUT: Duration = Duration::from_secs(15);

/// Requests from two panes may inspect the same running process at once.
#[derive(Default)]
pub(super) struct LiveReads {
    pending: Option<(String, tokio::time::Instant, Vec<ContextQuery>)>,
}
impl LiveReads {
    pub(super) async fn request(
        &mut self,
        rpc: &mut Rpc,
        query: ContextQuery,
        ready: bool,
    ) -> Result<()> {
        if !ready {
            let _ = query.0.try_send(Err("会话正在连接，请稍后重试".into()));
        } else if let Some((_, _, waiters)) = &mut self.pending {
            waiters.push(query);
        } else {
            let id = format!("fastvibe-context-{}", Uuid::new_v4());
            rpc.send(wire_request(&id)).await?;
            self.pending = Some((id, tokio::time::Instant::now() + TIMEOUT, vec![query]));
        }
        Ok(())
    }
    pub(super) async fn deadline(&self) {
        match &self.pending {
            Some((_, deadline, _)) => tokio::time::sleep_until(*deadline).await,
            None => std::future::pending().await,
        }
    }
    pub(super) fn settle(&mut self, value: Result<ContextReport, String>) {
        if let Some((_, _, waiters)) = self.pending.take() {
            for w in waiters {
                let _ = w.0.try_send(value.clone());
            }
        }
    }
    pub(super) fn observe(&mut self, v: &Value, cwd: &Path) -> bool {
        if let Some((id, _, _)) = &self.pending
            && v["type"] == "control_response"
            && v["response"]["request_id"].as_str() == Some(id)
        {
            self.settle(
                claude_control_body(&v["response"])
                    .and_then(|body| ContextReport::decode(body, cwd))
                    .map_err(|e| e.to_string()),
            );
            return true;
        }
        false
    }
}

pub(super) fn read(
    exe: &str,
    source: ContextSource,
    live: Option<&AgentRun>,
) -> Result<ContextResult> {
    let (tx, rx) = async_channel::bounded(1);
    if let Some(run) = live {
        run.respond(AgentCommand::ReadContext(ContextQuery(tx)))
            .map_err(|_| anyhow::anyhow!("会话暂时无法读取上下文"))?;
    } else {
        let exe = exe.to_owned();
        std::thread::spawn(move || {
            let result = (|| -> Result<_> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(read_saved(&exe, &source, &tx))
            })();
            let _ = tx.try_send(result.map_err(|e| format!("{e:#}")));
        });
    }
    Ok(rx)
}

async fn read_saved(
    exe: &str,
    source: &ContextSource,
    tx: &async_channel::Sender<Result<ContextReport, String>>,
) -> Result<ContextReport> {
    let mut cmd = Command::new(exe);
    cmd.current_dir(&source.directory).args([
        "-p",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--no-session-persistence",
        "--fork-session",
        "--resume",
        &source.binding.remote_id,
    ]);
    if !source.model.is_empty() && source.model != "default" {
        cmd.args(["--model", &source.model]);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut rpc = Rpc {
        stdin: child.stdin.take(),
        lines: BufReader::new(child.stdout.take().context("缺少标准输出")?).lines(),
        next: 0,
        pending: Default::default(),
    };
    let query = async {
        rpc.claude_control(commands::claude_initialize()).await?;
        let body = rpc
            .claude_control(wire_request("fastvibe-context-read"))
            .await?;
        ContextReport::decode(&body, &source.directory)
    };
    let result = tokio::select! {
        _ = tx.closed() => Err(anyhow::anyhow!("上下文浮层已关闭")),
        result = tokio::time::timeout(TIMEOUT, query) => result.context("读取上下文超时").and_then(|r| r),
    };
    kill(&mut child).await;
    result
}
