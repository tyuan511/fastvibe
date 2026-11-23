//! A user-initiated command result travels as a regular prompt through either adapter.
//! Chat surfaces project just its command while the assistant receives the full result.
use fastvibe_core::harness::model::ContentBlock;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

const REPORT: &str = "我运行了回复里的终端命令。下面是命令和终端结果，请结合当前任务继续。\n\n";
const MAX_COMMAND: usize = 16 * 1024;

pub fn runnable_command(command: &str) -> bool {
    !command.trim().is_empty()
        && command.encode_utf16().nth(MAX_COMMAND).is_none()
        && !command.chars().any(|c| {
            matches!(c,
        '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}' |
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalReport {
    pub terminal: Uuid,
    pub command: String,
    pub directory: PathBuf,
    pub status: String,
    pub output: String,
}

impl TerminalReport {
    pub fn parse(text: &str) -> Option<Self> {
        let report: Self = serde_json::from_str(text.strip_prefix(REPORT)?).ok()?;
        runnable_command(&report.command).then_some(report)
    }

    pub fn from_blocks(blocks: &[ContentBlock]) -> Option<Self> {
        let [ContentBlock::Text { text, .. }] = blocks else {
            return None;
        };
        Self::parse(text)
    }

    pub fn first_line(&self) -> &str {
        self.command.lines().next().unwrap_or_default()
    }

    pub fn extra_lines(&self) -> usize {
        self.command.split('\n').count() - 1
    }

    pub fn label(&self) -> String {
        let mut label = format!("运行了 {}", self.first_line());
        let extra = self.extra_lines();
        if extra > 0 {
            label.push_str(&format!(" +{extra} 行"));
        }
        label
    }

    pub fn prompt(&self) -> String {
        format!(
            "{REPORT}{}",
            serde_json::to_string_pretty(self).expect("serializable terminal report")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_run_requires_visible_text_within_the_utf16_limit() {
        assert!(runnable_command(&"🦊".repeat(MAX_COMMAND / 2)));
        assert!(!runnable_command(&format!(
            "{}x",
            "🦊".repeat(MAX_COMMAND / 2)
        )));
        assert!(runnable_command("pwd\n\techo 🦊"));
        assert!(!runnable_command(" \t\n"));
        for hidden in [
            '\0', '\u{1b}', '\r', '\u{7f}', '\u{9f}', '\u{ad}', '\u{61c}', '\u{180e}', '\u{200d}',
            '\u{2029}', '\u{202e}', '\u{2060}', '\u{2069}', '\u{feff}',
        ] {
            assert!(
                !runnable_command(&format!("pw{hidden}d")),
                "U+{:04X}",
                hidden as u32
            );
        }
    }
}
