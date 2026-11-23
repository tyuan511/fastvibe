//! Layout in logical pixels, before the desktop's UI scale is applied.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Small,
    #[default]
    Default,
    Large,
}

impl TextSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Default, Self::Large];
    pub const fn composer(self) -> f32 {
        match self {
            Self::Small => 12.,
            Self::Default => 13.,
            Self::Large => 14.,
        }
    }
    pub const fn prose(self) -> f32 {
        self.composer() - 1.
    }
    pub const fn column(self) -> f32 {
        48. * self.composer() + 8.
    }
}
