//! Permission modes shared by the composer, session configuration and native requests.
use super::{ConfigValue, HarnessId};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    ReadOnly,
    WorkspaceWrite,
    AutoReview,
    Ask,
    AcceptEdits,
    Plan,
    ClaudeAuto,
    FullAccess,
}

impl ApprovalMode {
    pub(crate) const CLAUDE_BUILD_MODES: [Self; 3] =
        [Self::ClaudeAuto, Self::AcceptEdits, Self::Ask];

    pub fn build_choice_id(self) -> Option<&'static str> {
        match self {
            Self::ClaudeAuto => Some("approve:claude-auto"),
            Self::AcceptEdits => Some("approve:acceptEdits"),
            Self::Ask => Some("approve"),
            _ => None,
        }
    }

    pub fn from_build_choice(id: &str) -> Option<Self> {
        Self::CLAUDE_BUILD_MODES
            .into_iter()
            .find(|mode| mode.build_choice_id() == Some(id))
    }

    pub(super) fn claude_permission_mode(self) -> &'static str {
        match self {
            Self::AcceptEdits => "acceptEdits",
            Self::Plan => "plan",
            Self::ClaudeAuto => "auto",
            _ => "default",
        }
    }

    pub fn choices(harness: HarnessId) -> &'static [Self] {
        use ApprovalMode::*;
        match harness {
            HarnessId::Codex => &[ReadOnly, WorkspaceWrite, AutoReview, FullAccess],
            HarnessId::ClaudeCode => {
                const CLAUDE: &[ApprovalMode] = &[Ask, AcceptEdits, Plan, ClaudeAuto, FullAccess];
                #[cfg(unix)]
                // Claude Code disallows bypassing permissions as root.
                if unsafe { libc::geteuid() } == 0 {
                    return &CLAUDE[..4];
                }
                CLAUDE
            }
            _ => &[Ask, FullAccess],
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::AutoReview => "agent",
            Self::Ask => "ask",
            Self::AcceptEdits => "acceptEdits",
            Self::Plan => "plan",
            // "auto" already means unconditional full access in stored FastVibe sessions.
            Self::ClaudeAuto => "claude-auto",
            Self::FullAccess => "auto",
        }
    }

    pub fn selected(harness: HarnessId, choices: &[Self], setting: Option<&ConfigValue>) -> Self {
        if let Some(ConfigValue::String(key)) = setting {
            // Keep historical full access identifiable even if it cannot be selected on this host.
            if key == Self::FullAccess.key() {
                return Self::FullAccess;
            }
            if let Some(&mode) = choices.iter().find(|mode| mode.key() == key) {
                return mode;
            }
        }
        let default = if harness == HarnessId::Codex {
            Self::WorkspaceWrite
        } else {
            Self::Ask
        };
        if choices.contains(&default) {
            default
        } else {
            choices.first().copied().unwrap_or(default)
        }
    }

    pub fn configured(harness: HarnessId, config: &BTreeMap<String, ConfigValue>) -> Self {
        Self::selected(harness, Self::choices(harness), config.get("approval_mode"))
    }

    pub fn next(self, choices: &[Self]) -> Option<Self> {
        let mut eligible = choices
            .iter()
            .copied()
            .filter(|&mode| mode != Self::FullAccess);
        eligible
            .clone()
            .skip_while(|&mode| mode != self)
            .nth(1)
            .or_else(|| eligible.next())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "只读",
            Self::WorkspaceWrite => "工作区访问",
            Self::AutoReview => "自动审查",
            Self::Ask => "编辑前询问",
            Self::AcceptEdits => "允许编辑",
            Self::Plan => "仅规划",
            Self::ClaudeAuto => "自动审核",
            Self::FullAccess => "完全访问",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ReadOnly => "修改文件、访问网络前需授权",
            Self::WorkspaceWrite => "可修改工作区。修改外部文件、联网需授权",
            Self::AutoReview => "仅在操作可能不安全时询问",
            Self::Ask => "修改文件或执行命令前询问",
            Self::AcceptEdits => "可直接编辑文件，执行命令前仍会询问",
            Self::Plan => "读取文件并制定计划，保留文件原样",
            Self::ClaudeAuto => "由 Claude 审核操作的权限请求",
            Self::FullAccess => "访问所有文件和网络，无需授权",
        }
    }
}

pub(super) struct CodexApproval {
    pub policy: &'static str,
    pub reviewer: &'static str,
    pub sandbox: &'static str,
    pub sandbox_policy: serde_json::Value,
}

pub(super) fn codex_policy(config: &BTreeMap<String, ConfigValue>) -> CodexApproval {
    use serde_json::json;
    let mode = ApprovalMode::configured(HarnessId::Codex, config);
    let (sandbox, sandbox_policy) = match mode {
        ApprovalMode::ReadOnly => (
            "read-only",
            json!({"type":"readOnly", "networkAccess":false}),
        ),
        ApprovalMode::FullAccess => ("danger-full-access", json!({"type":"dangerFullAccess"})),
        _ => (
            "workspace-write",
            json!({"type":"workspaceWrite", "networkAccess":false,
            "writableRoots":[], "excludeTmpdirEnvVar":false, "excludeSlashTmp":false}),
        ),
    };
    CodexApproval {
        policy: if mode == ApprovalMode::FullAccess {
            "never"
        } else {
            "on-request"
        },
        reviewer: if mode == ApprovalMode::AutoReview {
            "auto_review"
        } else {
            "user"
        },
        sandbox,
        sandbox_policy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_sessions_retain_the_policy_their_saved_mode_actually_used() {
        for (id, fallback) in [
            (HarnessId::Codex, ApprovalMode::WorkspaceWrite),
            (HarnessId::ClaudeCode, ApprovalMode::Ask),
        ] {
            for (saved, expected) in [
                (None, fallback),
                (Some("ask"), fallback),
                (Some("auto"), ApprovalMode::FullAccess),
                (Some("unknown"), fallback),
            ] {
                let setting = saved.map(|s| ConfigValue::String(s.into()));
                assert_eq!(
                    ApprovalMode::selected(id, ApprovalMode::choices(id), setting.as_ref()),
                    expected
                );
            }
            for &mode in ApprovalMode::choices(id) {
                let setting = ConfigValue::String(mode.key().into());
                assert_eq!(
                    ApprovalMode::selected(id, ApprovalMode::choices(id), Some(&setting)),
                    mode
                );
            }
        }
    }

    #[test]
    fn cycling_follows_driver_order_and_only_leaves_full_access() {
        use ApprovalMode::*;
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let choices = ApprovalMode::choices(harness);
            let ordinary: Vec<_> = choices
                .iter()
                .copied()
                .filter(|m| *m != FullAccess)
                .collect();
            assert_eq!(FullAccess.next(choices), Some(ordinary[0]));
            for (i, &mode) in ordinary.iter().enumerate() {
                assert_eq!(mode.next(choices), Some(ordinary[(i + 1) % ordinary.len()]));
            }
        }
        assert_eq!(FullAccess.next(&[FullAccess]), None);
        assert_eq!(Ask.next(&[]), None);
    }
}
