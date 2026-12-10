// SPDX-License-Identifier: GPL-3.0-only

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid configuration: {0}")]
    ConfigInvalid(String),
    #[error("profile not found: {0}")]
    ProfileNotFound(String),
    #[error("no matching monitor control device was found: {0}")]
    DeviceNotFound(String),
    #[error("multiple matching monitor control devices were found: {0}")]
    DeviceAmbiguous(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("{phase}: {source}; Set outcome is indeterminate and will not be retried")]
    SwitchIndeterminate {
        phase: &'static str,
        source: Box<AppError>,
    },
    #[error("unknown monitor KVM state: {0}")]
    UnknownState(String),
}

impl AppError {
    pub fn indeterminate_set(phase: &'static str, source: Self) -> Self {
        Self::SwitchIndeterminate {
            phase,
            source: Box::new(source),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::ConfigInvalid(_) => "config_invalid",
            Self::ProfileNotFound(_) => "profile_not_found",
            Self::DeviceNotFound(_) => "device_not_found",
            Self::DeviceAmbiguous(_) => "device_ambiguous",
            Self::PermissionDenied(_) => "permission_denied",
            Self::Transport(_) => "transport_error",
            Self::Protocol(_) => "protocol_error",
            Self::SwitchIndeterminate { source, .. } => source.code(),
            Self::UnknownState(_) => "unknown_state",
        }
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
