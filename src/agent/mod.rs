// SPDX-License-Identifier: GPL-3.0-only

#[cfg(feature = "gui")]
mod diagnostics;
#[cfg(feature = "gui")]
pub mod discovery;
#[cfg(all(feature = "gui", any(target_os = "macos", target_os = "windows")))]
pub(crate) mod displays;
#[cfg(feature = "gui")]
pub mod handoff;
pub mod identity;
#[cfg(feature = "gui")]
pub mod key_store;
#[cfg(feature = "gui")]
pub mod noise;
#[cfg(feature = "gui")]
pub mod pairing;
#[cfg(feature = "gui")]
pub mod platform;
pub mod platform_input;
#[cfg(feature = "gui")]
pub mod readiness;
#[cfg(feature = "gui")]
mod recovery;
#[cfg(feature = "gui")]
pub mod runtime;
pub mod settings;
#[cfg(feature = "gui")]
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
