// SPDX-License-Identifier: GPL-3.0-only

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
pub(super) mod windows;

use crate::error::{AppError, Result};

use super::identity::DisplayIdentity;

pub fn probe_displays() -> Result<Vec<DisplayIdentity>> {
    #[cfg(target_os = "windows")]
    {
        return windows::probe_displays();
    }

    #[cfg(target_os = "macos")]
    {
        return macos::probe_displays();
    }

    #[allow(unreachable_code)]
    Err(AppError::Transport(
        "GUI display identity is supported only on macOS and Windows".into(),
    ))
}

pub fn select_dualup() -> Result<DisplayIdentity> {
    let matches: Vec<_> = probe_displays()?
        .into_iter()
        .filter(|display| display.normalized_monitor_identity().is_ok())
        .collect();
    match matches.as_slice() {
        [] => Err(AppError::DeviceNotFound(
            "no active display exposed a supported DualUp EDID identity".into(),
        )),
        [display] => Ok(display.clone()),
        _ => Err(AppError::DeviceAmbiguous(format!(
            "{} active displays exposed supported DualUp identities",
            matches.len()
        ))),
    }
}
