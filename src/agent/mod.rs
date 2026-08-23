// SPDX-License-Identifier: GPL-3.0-only

pub mod discovery;
pub mod handoff;
pub mod identity;
pub mod key_store;
pub mod noise;
pub mod pairing;
pub mod platform;
pub mod platform_input;
pub mod readiness;
pub mod runtime;
pub mod settings;
pub mod startup;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlatformKind {
    Macos,
    Windows,
}

impl PlatformKind {
    pub const fn current() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else {
            None
        }
    }

    pub const fn is_opposite(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Macos, Self::Windows) | (Self::Windows, Self::Macos)
        )
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Macos => "macOS",
            Self::Windows => "Windows",
        }
    }
}
