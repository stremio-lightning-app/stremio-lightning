//! Typed identifiers and `LocalExtras` switches for compiled-in plugins.

use crate::plumbing::local_settings::LocalExtras;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPluginId {
    AniSkip,
    PauseOnLostFocus,
    VideoEnhancer,
}

impl BuiltinPluginId {
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::AniSkip => "builtin:aniskip",
            Self::PauseOnLostFocus => "builtin:pause-on-lost-focus",
            Self::VideoEnhancer => "builtin:video-enhancer",
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "builtin:aniskip" => Some(Self::AniSkip),
            "builtin:pause-on-lost-focus" => Some(Self::PauseOnLostFocus),
            "builtin:video-enhancer" => Some(Self::VideoEnhancer),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    SkipIntros,
    PauseOnLostFocus,
    VideoEnhancer,
}

impl Switch {
    #[must_use]
    pub fn reads(self, extras: &LocalExtras) -> bool {
        match self {
            Self::SkipIntros => extras.skip_intros,
            Self::PauseOnLostFocus => extras.pause_on_lost_focus,
            Self::VideoEnhancer => extras.video_enhancer,
        }
    }

    pub fn writes(self, extras: &mut LocalExtras, enabled: bool) {
        match self {
            Self::SkipIntros => extras.skip_intros = enabled,
            Self::PauseOnLostFocus => extras.pause_on_lost_focus = enabled,
            Self::VideoEnhancer => extras.video_enhancer = enabled,
        }
    }
}
