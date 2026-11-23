//! Commands offered by the currently selected driver in a working directory.
use super::*;
use std::{collections::HashSet, time::Duration};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

const BUILTINS: &[(&str, &str, &str)] = &[
    ("plan", "切换计划模式", ""),
    ("mcp", "查看 MCP 服务或重新连接", "[reconnect]"),
    ("skills", "列出当前项目可用的技能", ""),
    ("status", "查看当前会话的模型、权限和工作目录", ""),
    ("review", "审查工作区改动，或按说明审查", "[审查说明]"),
    ("review-branch", "对照指定分支审查改动", "<分支>"),
    ("review-commit", "审查指定提交", "<提交>"),
    ("compact", "整理会话上下文", ""),
    (
        "goal",
        "设置、暂停、恢复或清除会话目标",
        "<目标 | pause | resume | clear>",
    ),
    ("rename", "重命名当前会话", "<新名称>"),
];

pub(super) fn builtins() -> Vec<SlashCommand> {
    BUILTINS
        .iter()
        .map(|&(name, description, hint)| SlashCommand {
            name: name.into(),
            description: description.into(),
            hint: hint.into(),
        })
        .collect()
}

pub(super) fn parse(prompt: &str) -> Option<(&str, &str)> {
    let text = prompt.trim().strip_prefix('/')?;
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    if name.starts_with('$') && name.len() > 1 {
        return Some((name, rest.trim()));
    }
    let &(name, _, _) = BUILTINS
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(name))?;
    Some((name, rest.trim()))
}

fn skill_entries(value: &Value) -> Result<Vec<&Value>> {
    Ok(value["data"]
        .as_array()
        .context("缺少技能列表")?
        .iter()
        .flat_map(|row| row["skills"].as_array().into_iter().flatten())
        .filter(|s| s["enabled"].as_bool() != Some(false))
        .collect())
}

fn skill_description(skill: &Value) -> &str {
    skill["shortDescription"]
        .as_str()
        .or_else(|| skill["description"].as_str())
        .unwrap_or("")
}

pub(super) fn offered(prompt: &str, commands: &[SlashCommand]) -> bool {
    prompt
        .split_whitespace()
        .next()
        .and_then(|s| s.strip_prefix('/'))
        .is_some_and(|name| commands.iter().any(|c| c.name == name))
}

fn claude_list(body: &Value) -> Vec<SlashCommand> {
    let mut omit: HashSet<&str> = [
        "clear",
        "cost",
        "keybindings-help",
        "login",
        "logout",
        "output-style:new",
        "release-notes",
        "todos",
    ]
    .into_iter()
    .collect();
    omit.extend(
        body["terminal_slash_commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    body["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| {
            let name = command["name"].as_str().or_else(|| command.as_str())?;
            if name.is_empty() || name.contains(char::is_whitespace) || !omit.insert(name) {
                return None;
            }
            let hint = &command["argumentHint"];
            Some(SlashCommand {
                name: name.into(),
                description: command["description"].as_str().unwrap_or("").into(),
                hint: hint.as_str().map(str::to_owned).unwrap_or_else(|| {
                    hint.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
            })
        })
        .collect()
}

/// Current root-session metadata can change when a plugin reloads mid-turn.
/// A name-only SDK init notification keeps descriptions supplied by initialize.
pub(super) fn claude_catalog_update(
    frame: &Value,
    current: &[SlashCommand],
    terminal: &mut HashSet<String>,
) -> Option<Vec<SlashCommand>> {
    let body = match (frame["type"].as_str()?, frame["subtype"].as_str()) {
        ("control_response", _) if frame["response"]["request_id"] == "fastvibe-initialize" => {
            &frame["response"]["response"]
        }
        ("system", Some("init" | "commands_changed")) => frame,
        _ => return None,
    };
    if let Some(list) = body["terminal_slash_commands"].as_array() {
        *terminal = list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    let commands = body
        .get("commands")
        .or_else(|| body.get("slash_commands"))?
        .as_array()?;
    let mut next = claude_list(&json!({"commands":commands,"terminal_slash_commands":terminal}));
    for c in &mut next {
        if let Some(old) = current.iter().find(|old| old.name == c.name) {
            if c.description.is_empty() {
                c.description.clone_from(&old.description);
            }
            if c.hint.is_empty() {
                c.hint.clone_from(&old.hint);
            }
        }
    }
    Some(next)
}

pub type CommandCatalog = async_channel::Receiver<Result<Vec<SlashCommand>, String>>;

pub(super) fn discover(driver: HarnessId, exe: String, cwd: PathBuf) -> CommandCatalog {
    metadata::read(
        driver,
        exe,
        Some(cwd.clone()),
        Duration::from_secs(15),
        "读取命令列表超时",
        async move |rpc| {
            if driver == HarnessId::Codex {
                rpc.init().await?;
                let data = rpc.call("skills/list", json!({"cwds":[cwd]})).await?;
                let mut list = builtins();
                let mut seen = HashSet::new();
                for s in skill_entries(&data)? {
                    if let Some(name) = s["name"]
                        .as_str()
                        .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))
                        && seen.insert(name)
                    {
                        list.push(SlashCommand {
                            name: format!("${name}"),
                            description: skill_description(s).into(),
                            hint: String::new(),
                        });
                    }
                }
                return Ok(list);
            }
            let body = rpc.claude_control(claude_initialize()).await?;
            Ok(claude_list(&body))
        },
    )
}

pub(super) fn claude_initialize() -> Value {
    json!({"type":"control_request","request_id":"fastvibe-initialize","request":{"subtype":"initialize","hooks":{},"sdkMcpServers":[]}})
}

mod execute;
pub(super) use execute::start;
