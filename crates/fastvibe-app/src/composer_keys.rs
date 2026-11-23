//! The send preference applies to all conversation editors and their shortcut hints.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SendKey {
    #[default]
    Enter,
    ModEnter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterIntent {
    Newline,
    Send,
    Steer,
}

impl SendKey {
    pub fn intent(self, primary_modifier: bool, shift: bool, can_steer: bool) -> EnterIntent {
        let sends = match self {
            Self::Enter => !shift,
            Self::ModEnter => primary_modifier,
        };
        if !sends {
            EnterIntent::Newline
        } else if can_steer && primary_modifier && (self == Self::Enter || shift) {
            EnterIntent::Steer
        } else {
            EnterIntent::Send
        }
    }

    pub fn send_shortcut(self) -> &'static str {
        match self {
            Self::Enter => "Enter",
            Self::ModEnter if cfg!(target_os = "macos") => "⌘Enter",
            Self::ModEnter => "Ctrl+Enter",
        }
    }
    pub fn steer_shortcut(self) -> &'static str {
        match (self, cfg!(target_os = "macos")) {
            (Self::Enter, true) => "⌘Enter",
            (Self::Enter, false) => "Ctrl+Enter",
            (Self::ModEnter, true) => "⇧⌘Enter",
            (Self::ModEnter, false) => "Ctrl+Shift+Enter",
        }
    }
    pub fn newline_shortcut(self) -> &'static str {
        match self {
            Self::Enter => "Shift+Enter",
            Self::ModEnter => "Enter",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EnterIntent::*, SendKey::*};
    #[test]
    fn welcome_followups_and_secondary_editors_use_the_same_send_chord() {
        // Plain Enter, Shift+Enter, Mod+Enter and Mod+Shift+Enter.
        let chords = [(false, false), (false, true), (true, false), (true, true)];
        assert_eq!(
            chords.map(|(m, s)| Enter.intent(m, s, false)),
            [Send, Newline, Send, Newline]
        );
        assert_eq!(
            chords.map(|(m, s)| Enter.intent(m, s, true)),
            [Send, Newline, Steer, Newline]
        );
        assert_eq!(
            chords.map(|(m, s)| ModEnter.intent(m, s, false)),
            [Newline, Newline, Send, Send]
        );
        assert_eq!(
            chords.map(|(m, s)| ModEnter.intent(m, s, true)),
            [Newline, Newline, Send, Steer]
        );
    }
}
